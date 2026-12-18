//! Muse elements that span lines.
//!
//! `<verbatim>`, `<code>` and `<math>` run to their close tag across blank
//! lines and blocks. `<class>` runs to its close tag up to the next blank
//! line. The reader joins the lines of each such element into one line, so
//! that the block reader keeps the element in one block. In compat mode, an
//! element without a close tag is the parse error of Pandoc.

use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::ReaderOptions;

use super::muse::{last_brace_close, raw_open, raw_region_end};
use crate::CrateResult as Result;
use crate::inline::{MUSE_RAW_TAGS, muse_scan};

/// The lines of the input and the byte offset of each line.
struct Lines<'a> {
    input: &'a str,
    lines: Vec<&'a str>,
    starts: Vec<usize>,
    /// The index of the last line with `}}}`.
    last_brace_close: Option<usize>,
}

impl<'a> Lines<'a> {
    fn new(input: &'a str, lines: Vec<&'a str>) -> Self {
        let starts = lines
            .iter()
            .map(|line| line.as_ptr() as usize - input.as_ptr() as usize)
            .collect();
        let last_brace_close = last_brace_close(&lines);
        Self {
            input,
            lines,
            starts,
            last_brace_close,
        }
    }

    fn end(&self, index: usize) -> usize {
        self.starts.copy_at(index) + self.lines.at(index).len()
    }

    /// Returns the index of the line that holds `offset`, or whose line end
    /// is at `offset`.
    fn line_of(&self, offset: usize) -> usize {
        self.starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1)
    }

    fn blank(&self, index: usize) -> bool {
        self.lines.at(index).trim().is_empty()
    }

    fn raw_open(&self, index: usize) -> bool {
        raw_open(&self.lines, index, self.last_brace_close).is_some()
    }

    fn raw_region(&self, index: usize) -> Option<usize> {
        raw_region_end(&self.lines, index, self.last_brace_close)
    }

    /// Returns the end of the lines from `from` that the reader reads as one
    /// text: the first blank line, or the first region whose text is not
    /// markup unless `blank_only`.
    fn run_end(&self, from: usize, blank_only: bool) -> usize {
        (from..self.lines.len())
            .find(|&index| self.blank(index) || !blank_only && self.raw_open(index))
            .unwrap_or(self.lines.len())
    }
}

/// Joins the lines of each Muse element that spans lines into one line.
pub(super) fn join<'a>(
    input: &'a str,
    lines: Vec<&'a str>,
    names: &[(usize, &str)],
    options: &ReaderOptions,
    native: bool,
) -> Result<Vec<&'a str>> {
    let source = Lines::new(input, lines);
    let count = source.lines.len();
    let mut out = Vec::with_capacity(count);
    // The offset from which each close tag of `MUSE_RAW_TAGS` is missing.
    let mut missing = [usize::MAX; 3];
    let mut index = 0;
    while index < count {
        if source.blank(index) {
            out.push(source.lines.copy_at(index));
            index += 1;
            continue;
        }
        if let Some(last) = source.raw_region(index) {
            out.extend_from_slice(source.lines.at(index..=last));
            index = last + 1;
            continue;
        }
        let mut end = source.run_end(index + 1, false);
        if !may_span(input.at(source.starts.copy_at(index)..source.end(end - 1))) {
            out.extend_from_slice(source.lines.at(index..end));
            index = end;
            continue;
        }
        let mut class_open = false;
        let mut cursor = source.starts.copy_at(index);
        let mut joins = Vec::new();
        loop {
            // The scan of the whole run, when no join changed the run.
            let mut whole = None;
            'raw: while cursor < source.end(end - 1) {
                let base = cursor;
                let scan = muse_scan(input.at(base..source.end(end - 1)), options);
                for &(at, tag) in &scan.raw {
                    let at = base + at;
                    let (open, close) = MUSE_RAW_TAGS.copy_at(tag);
                    let Some(close_at) =
                        find_close(input, at + open.len(), close, &mut missing[tag])
                    else {
                        if native {
                            continue;
                        }
                        return Err(parse_error(&source, names, count + 1, "end of input"));
                    };
                    let last = source.line_of(close_at);
                    joins.push((source.line_of(at), last));
                    cursor = close_at + close.len();
                    end = end.max(source.run_end(last + 1, class_open));
                    continue 'raw;
                }
                whole = (base == source.starts.copy_at(index)).then_some(scan);
                break;
            }
            let base = source.starts.copy_at(index);
            let scan =
                whole.unwrap_or_else(|| muse_scan(input.at(base..source.end(end - 1)), options));
            for (start, finish) in scan.pairs {
                let (first, last) = (
                    source.line_of(base + start),
                    source.line_of(base + finish - 1),
                );
                if first < last {
                    joins.push((first, last));
                }
            }
            if scan.class.is_some() {
                if !class_open && end < count && !source.blank(end) {
                    class_open = true;
                    cursor = source.starts.copy_at(end);
                    end = source.run_end(end, true);
                    continue;
                }
                if !native {
                    return Err(parse_error(&source, names, end + 1, "'\\n'"));
                }
            }
            break;
        }
        joins.sort_cold();
        let mut next = index;
        let mut joins = joins.into_iter().peekable();
        while let Some((first, mut last)) = joins.next() {
            if first < next {
                continue;
            }
            while let Some(&(other, other_last)) = joins.peek()
                && other <= last
            {
                last = last.max(other_last);
                joins.next();
            }
            out.extend_from_slice(source.lines.at(next..first));
            out.push(input.at(source.starts.copy_at(first)..source.end(last)));
            next = last + 1;
        }
        out.extend_from_slice(source.lines.at(next..end));
        index = end;
    }
    Ok(out)
}

/// Returns `true` when `text` has a tag of an element that can span lines.
fn may_span(text: &str) -> bool {
    ["<verbatim>", "<code>", "<math>", "<class"]
        .iter()
        .any(|tag| text.contains(tag))
}

/// Returns the offset of the first `close` at or after `from`. `missing` is
/// the offset from which `close` is known to be missing.
fn find_close(input: &str, from: usize, close: &str, missing: &mut usize) -> Option<usize> {
    if from >= *missing {
        return None;
    }
    match input.get(from..).and_then(|tail| tail.find(close)) {
        Some(offset) => Some(from + offset),
        None => {
            *missing = from;
            None
        }
    }
}

/// Writes the parse error of Pandoc at the first column of the line at
/// `index`. Pandoc adds two empty lines after the input, so `index` can be
/// one or two past the last line.
fn parse_error(
    source: &Lines,
    names: &[(usize, &str)],
    index: usize,
    unexpected: &str,
) -> crate::BoxError {
    let offset = source
        .starts
        .get(index)
        .copied()
        .unwrap_or(source.input.len());
    let file = names.partition_point(|&(start, _)| start <= offset);
    let (file_start, name) = file
        .checked_sub(1)
        .map_or((0, ""), |file| names.copy_at(file));
    let row = index + 1 - source.line_of(file_start);
    let text = source.lines.get(index).copied().unwrap_or("");
    let name = if name.is_empty() {
        String::new()
    } else {
        weavon_ast::join_text!(weavon_ast::json::show_string(name), " ")
    };
    crate::BoxError(Box::new(weavon_core::Error::Parse(
        weavon_core::shared::text_owned(format!(
            "Error at {name}(line {row}, column 1):\nunexpected {unexpected}\n{text}\n^"
        )),
    )))
}
