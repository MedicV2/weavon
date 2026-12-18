//! CSV and TSV readers.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

use std::borrow::Cow;
use std::ops::ControlFlow;
use std::sync::Arc;

use weavon_ast::{Block, Cell, ColSpec, Inline, Pandoc, Row, Table, TableBody, TableHead};
use weavon_core::shared::show_char as quoted_character;
use weavon_core::{
    Context, Error, FormatId, Limits, Reader, ReaderOptions, Result, Sources, Writer,
};

/// The syntax of delimited text.
#[derive(Clone, Copy, Debug)]
pub struct CsvOptions {
    /// The ASCII field separator.
    pub delimiter: u8,
    /// The ASCII quote character, if the format supports quoted fields.
    pub quote: Option<u8>,
    /// Keep horizontal white space immediately after a separator.
    pub keep_space: bool,
}

/// Returns the reader for a supported format.
pub fn reader(format: &str) -> Option<Reader> {
    let (delimiter, quote) = match FormatId::from_name(format) {
        Some(FormatId::Csv) => (b',', Some(b'"')),
        Some(FormatId::Tsv) => (b'\t', None),
        _ => return None,
    };
    let options = CsvOptions {
        delimiter,
        quote,
        keep_space: false,
    };
    Some(Reader::Text(Arc::new(
        move |sources: &Sources, _: &ReaderOptions, context: &mut Context| {
            let mut remaining = context.limits.max_input_size;
            let mut input = String::new();
            for (index, source) in sources.0.iter().enumerate() {
                let size = source.text.len() as u64 + if index > 0 { 1 } else { 0 };
                remaining = remaining.checked_sub(size).ok_or_else(input_limit)?;
                if index > 0 {
                    input.push('\n');
                }
                let text = source.text.strip_prefix('\u{feff}').unwrap_or(&source.text);
                input.extend(text.chars().filter(|&ch| ch != '\r'));
                if !text.is_empty() && !input.ends_with('\n') {
                    remaining = remaining.checked_sub(1).ok_or_else(input_limit)?;
                    input.push('\n');
                }
            }
            let blocks = read_table_with_control(&input, options, &context.limits, || {
                context.check_deadline()
            })?
            .map(|table| Block::Table(Box::new(table)))
            .into_iter()
            .collect();
            Ok(Pandoc {
                blocks,
                ..Pandoc::default()
            })
        },
    )))
}

/// Returns the writer for a supported format.
pub fn writer(_format: &str) -> Option<Writer> {
    None
}

/// Reads a table. The first record sets the table width.
///
/// The input uses line feeds as record endings and has no byte order mark.
/// The cell limit applies to the empty cells generated to pad short records.
pub fn read_table(input: &str, options: CsvOptions, limits: &Limits) -> Result<Option<Table>> {
    read_table_with_control(input, options, limits, || Ok(()))
}

fn read_table_with_control(
    input: &str,
    options: CsvOptions,
    limits: &Limits,
    check: impl Fn() -> Result<()>,
) -> Result<Option<Table>> {
    if input.len() as u64 > limits.max_input_size {
        return Err(input_limit());
    }
    if !options.delimiter.is_ascii()
        || options.delimiter == b'\n'
        || options
            .quote
            .is_some_and(|quote| !quote.is_ascii() || quote == b'\n' || quote == options.delimiter)
    {
        return Err(Error::App(weavon_core::shared::text_from(
            "invalid delimited text options",
        )));
    }
    let mut scanner = Scanner {
        input,
        options,
        pos: 0,
    };
    let Some(header) = scanner.record(usize::MAX)? else {
        return Ok(None);
    };
    let width = header.cells.len();
    let mut padding = limits.max_table_cells;
    let mut body = TableBody::default();
    while let Some(mut row) = scanner.record(width)? {
        if body.body.len().is_multiple_of(128) {
            check()?;
        }
        padding = padding
            .checked_sub(width - row.cells.len())
            .ok_or_else(|| {
                Error::App(weavon_core::shared::text_from(
                    "the table exceeds the padding cell limit",
                ))
            })?;
        row.cells.resize_with(width, Cell::default);
        body.body.push(row);
    }
    Ok(Some(Table {
        col_specs: vec![ColSpec::default(); width],
        head: TableHead {
            rows: vec![header],
            ..TableHead::default()
        },
        bodies: vec![body],
        ..Table::default()
    }))
}

/// Converts raw field text into a Pandoc table [`Cell`].
pub fn parse_cell(text: &str) -> Cell {
    cell(text)
}

/// Streams records from delimited text without copying the full input or
/// building AST cells upfront.
///
/// Handles `\r\n`, `\n`, and `\r` line endings in place, keeps all columns of
/// ragged rows (never dropping extra fields), enforces `max_fields_per_row`
/// while scanning each row, and stops immediately when `on_record` returns
/// [`ControlFlow::Break`].
///
/// # Errors
///
/// Invalid options, malformed quotes, or a row exceeding `max_fields_per_row`
/// return an error.
pub fn scan_records<'a, F>(
    input: &'a str,
    options: CsvOptions,
    max_fields_per_row: usize,
    mut on_record: F,
) -> Result<()>
where
    F: FnMut(&[Cow<'a, str>]) -> Result<ControlFlow<()>>,
{
    if !options.delimiter.is_ascii()
        || matches!(options.delimiter, b'\n' | b'\r')
        || options.quote.is_some_and(|quote| {
            !quote.is_ascii() || matches!(quote, b'\n' | b'\r') || quote == options.delimiter
        })
    {
        return Err(Error::App(weavon_core::shared::text_from(
            "invalid delimited text options",
        )));
    }
    let mut scanner = StreamScanner {
        input,
        options,
        pos: 0,
    };
    let mut fields: Vec<Cow<'a, str>> = Vec::new();
    while scanner.record(&mut fields, max_fields_per_row)? {
        if let ControlFlow::Break(()) = on_record(&fields)? {
            break;
        }
    }
    Ok(())
}

struct StreamScanner<'a> {
    input: &'a str,
    options: CsvOptions,
    pos: usize,
}

impl<'a> StreamScanner<'a> {
    fn byte(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    fn rest(&self) -> &'a str {
        weavon_core::shared::str_from(self.input, self.pos)
    }

    fn at_line_end(&self) -> bool {
        matches!(self.byte(), Some(b'\n' | b'\r'))
    }

    fn consume_line_end(&mut self) {
        if self.byte() == Some(b'\r') {
            self.pos += 1;
            if self.byte() == Some(b'\n') {
                self.pos += 1;
            }
        } else if self.byte() == Some(b'\n') {
            self.pos += 1;
        }
    }

    fn record(&mut self, fields: &mut Vec<Cow<'a, str>>, max_fields: usize) -> Result<bool> {
        fields.clear();
        if self.byte().is_none() || self.at_line_end() {
            self.finish()?;
            return Ok(false);
        }
        loop {
            if fields.len() >= max_fields {
                return Err(Error::App(
                    weavon_ast::join_text!("row exceeds the maximum field limit of ", max_fields)
                        .into(),
                ));
            }
            let text = match self.options.quote {
                Some(quote) if self.byte() == Some(quote) => self.quoted(quote)?,
                _ => self.unquoted(),
            };
            fields.push(text);
            if self.byte() != Some(self.options.delimiter) {
                if self.at_line_end() {
                    self.consume_line_end();
                } else {
                    self.finish()?;
                }
                return Ok(true);
            }
            self.pos += 1;
            if !self.options.keep_space {
                while self.byte().is_some_and(|byte| {
                    byte != self.options.delimiter && matches!(byte, b' ' | b'\t')
                }) {
                    self.pos += 1;
                }
            }
        }
    }

    fn unquoted(&mut self) -> Cow<'a, str> {
        let start = self.pos;
        let bytes = self.input.as_bytes();
        while let Some(&byte) = bytes.get(self.pos) {
            if byte == self.options.delimiter || byte == b'\n' || byte == b'\r' {
                break;
            }
            self.pos += 1;
        }
        Cow::Borrowed(weavon_core::shared::str_range(self.input, start, self.pos))
    }

    fn quoted(&mut self, quote: u8) -> Result<Cow<'a, str>> {
        self.pos += 1;
        let start = self.pos;
        let mut segment = start;
        let mut decoded = None::<String>;
        loop {
            let Some(end_rel) = self
                .rest()
                .as_bytes()
                .iter()
                .position(|&byte| byte == quote)
            else {
                self.pos = self.input.len();
                return Err(self.error(None, true));
            };
            self.pos += end_rel + 1;
            let end = self.pos - 1;
            if self.byte() != Some(quote) {
                let text = if let Some(mut text) = decoded {
                    push_normalized_field(
                        &mut text,
                        weavon_core::shared::str_range(self.input, segment, end),
                    );
                    Cow::Owned(text)
                } else {
                    let raw = weavon_core::shared::str_range(self.input, start, end);
                    if raw.as_bytes().contains(&b'\r') {
                        let mut clean = String::with_capacity(raw.len());
                        push_normalized_field(&mut clean, raw);
                        Cow::Owned(clean)
                    } else {
                        Cow::Borrowed(raw)
                    }
                };
                if self.byte() != Some(self.options.delimiter) {
                    while self.byte().is_some_and(|byte| {
                        byte != self.options.delimiter && matches!(byte, b' ' | b'\t')
                    }) {
                        self.pos += 1;
                    }
                    if self.byte().is_some()
                        && !self.at_line_end()
                        && self.byte() != Some(self.options.delimiter)
                    {
                        return Err(self.error(Some("white space or end of input"), false));
                    }
                }
                return Ok(text);
            }
            let text = decoded.get_or_insert_with(String::new);
            push_normalized_field(
                text,
                weavon_core::shared::str_range(self.input, segment, end),
            );
            text.push(char::from(quote));
            self.pos += 1;
            segment = self.pos;
        }
    }

    fn finish(&mut self) -> Result<()> {
        self.pos = self.input.len() - self.rest().trim_start().len();
        if self.byte().is_none() {
            Ok(())
        } else {
            Err(self.error(Some("end of input"), false))
        }
    }

    fn error(&self, expected: Option<&str>, quoted_eof: bool) -> Error {
        Scanner {
            input: self.input,
            options: self.options,
            pos: self.pos,
        }
        .error(expected, quoted_eof)
    }
}

fn push_normalized_field(out: &mut String, mut text: &str) {
    while let Some((line, rest)) = text.split_once('\r') {
        out.push_str(line);
        out.push('\n');
        text = rest.strip_prefix('\n').unwrap_or(rest);
    }
    out.push_str(text);
}

fn input_limit() -> Error {
    Error::App(weavon_core::shared::text_from(
        "the table exceeds the input size limit",
    ))
}

struct Scanner<'a> {
    input: &'a str,
    options: CsvOptions,
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn byte(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    fn rest(&self) -> &'a str {
        weavon_core::shared::str_from(self.input, self.pos)
    }

    fn record(&mut self, width: usize) -> Result<Option<Row>> {
        if self.byte().is_none_or(|byte| byte == b'\n') {
            self.finish()?;
            return Ok(None);
        }
        let mut row = Row::default();
        let mut index = 0;
        loop {
            let keep = index < width;
            let text = match self.options.quote {
                Some(quote) if self.byte() == Some(quote) => {
                    self.quoted(quote, index == 0, keep)?
                }
                _ => self.unquoted(keep),
            };
            let delimiter = self.byte() == Some(self.options.delimiter);
            if let Some(text) = text {
                row.cells.push(cell(&text));
            }
            if !delimiter {
                if self.byte() == Some(b'\n') {
                    self.pos += 1;
                } else {
                    self.finish()?;
                }
                return Ok(Some(row));
            }
            self.pos += 1;
            if !self.options.keep_space {
                while self.byte().is_some_and(|byte| {
                    byte != self.options.delimiter && matches!(byte, b' ' | b'\t')
                }) {
                    self.pos += 1;
                }
            }
            index += 1;
        }
    }

    fn unquoted(&mut self, keep: bool) -> Option<Cow<'a, str>> {
        let start = self.pos;
        while self
            .byte()
            .is_some_and(|byte| byte != b'\n' && byte != self.options.delimiter)
        {
            self.pos += 1;
        }
        keep.then(|| Cow::Borrowed(weavon_core::shared::str_range(self.input, start, self.pos)))
    }

    fn quoted(&mut self, quote: u8, first: bool, keep: bool) -> Result<Option<Cow<'a, str>>> {
        self.pos += 1;
        let start = self.pos;
        let mut segment = start;
        let mut decoded = None::<String>;
        loop {
            let Some(end) = self
                .rest()
                .as_bytes()
                .iter()
                .position(|&byte| byte == quote)
            else {
                self.pos = self.input.len();
                return Err(self.error(None, true));
            };
            self.pos += end + 1;
            let end = self.pos - 1;
            if self.byte() != Some(quote) {
                let text = if let Some(mut text) = decoded {
                    text.push_str(weavon_core::shared::str_range(self.input, segment, end));
                    Some(Cow::Owned(text))
                } else {
                    keep.then(|| {
                        Cow::Borrowed(weavon_core::shared::str_range(self.input, start, end))
                    })
                };
                if self.byte() != Some(self.options.delimiter) {
                    if first && start == end {
                        return Err(self.error(None, false));
                    }
                    if self
                        .rest()
                        .chars()
                        .next()
                        .is_some_and(|ch| !ch.is_whitespace())
                    {
                        return Err(self.error(Some("white space or end of input"), false));
                    }
                }
                return Ok(text);
            }
            if keep {
                let text = decoded.get_or_insert_with(String::new);
                text.push_str(weavon_core::shared::str_range(self.input, segment, end));
                text.push(char::from(quote));
            }
            self.pos += 1;
            segment = self.pos;
        }
    }

    fn finish(&mut self) -> Result<()> {
        self.pos = self.input.len() - self.rest().trim_start().len();
        if self.byte().is_none() {
            Ok(())
        } else {
            Err(self.error(Some("end of input"), false))
        }
    }

    fn error(&self, expected: Option<&str>, quoted_eof: bool) -> Error {
        let before = weavon_core::shared::str_to(self.input, self.pos);
        let line = before.bytes().filter(|&byte| byte == b'\n').count() + 1;
        let line = line + usize::from(quoted_eof);
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .chars()
            .fold(0, |width, ch| {
                if ch == '\t' {
                    width + 8 - width % 8
                } else {
                    width + 1
                }
            })
            + 1;
        let unexpected = match self.rest().chars().next() {
            Some(ch) => quoted_character(ch),
            None if !quoted_eof && expected.is_none() => "'\\n'".into(),
            None => "end of input".into(),
        };
        let mut message =
            format!("Error at \"csv\" (line {line}, column {column}):\nunexpected {unexpected}");
        if let Some(expected) = expected {
            message.push_str("\nexpecting ");
            message.push_str(expected);
        }
        Error::Parse(message.into())
    }
}

fn cell(text: &str) -> Cell {
    let mut parts = Vec::new();
    let mut lines = text.split('\n').peekable();
    let mut after_break = false;
    while let Some(mut line) = lines.next() {
        if after_break {
            line = line.trim_start_matches([' ', '\t']);
        }
        if lines.peek().is_some() {
            line = line.trim_end_matches([' ', '\t']);
        }
        let mut space = false;
        let mut start = 0;
        for (pos, ch) in line.char_indices() {
            let horizontal = matches!(ch, ' ' | '\t');
            if horizontal != space {
                if space {
                    parts.push(Inline::Space);
                } else if pos > start {
                    parts.push(Inline::Str(weavon_core::shared::text_from(
                        weavon_core::shared::str_range(line, start, pos),
                    )));
                }
                start = pos;
                space = horizontal;
            }
        }
        if space {
            parts.push(Inline::Space);
        } else if start < line.len() {
            parts.push(Inline::Str(weavon_core::shared::text_from(
                weavon_core::shared::str_from(line, start),
            )));
        }
        if lines.peek().is_some() {
            parts.push(Inline::LineBreak);
            after_break = true;
        }
    }
    if text.ends_with('\n') {
        parts.pop();
    }
    Cell {
        content: if parts.is_empty() {
            Vec::new()
        } else {
            vec![Block::Plain(parts)]
        },
        ..Cell::default()
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    fn csv(input: &str, limits: Limits) -> Result<Pandoc> {
        let mut context = Context::pure();
        context.limits = limits;
        let Reader::Text(reader) = reader("csv").unwrap() else {
            unreachable!();
        };
        reader.read(
            &Sources::from_text(input),
            &ReaderOptions::default(),
            &mut context,
        )
    }

    #[test]
    fn a_cancelled_csv_read_stops_before_a_malformed_last_row() {
        let mut context = Context::pure();
        let token = weavon_core::CancelToken::new();
        context.set_cancel_token(Some(token.clone()));
        let Reader::Text(reader) = reader("csv").unwrap() else {
            unreachable!();
        };
        let input = "a,b\n".repeat(1024) + "\"unclosed";
        token.cancel();
        let result = reader.read(
            &Sources::from_text(&input),
            &ReaderOptions::default(),
            &mut context,
        );
        assert!(matches!(result, Err(Error::Cancelled)));
    }

    #[test]
    fn counts_only_padding_cells() {
        let limits = Limits {
            max_table_cells: 1,
            ..Limits::default()
        };
        assert!(csv("a,b\n1,2,3\n4\n5,6", limits).is_ok());
        assert!(matches!(csv("a,b\n1\n2", limits), Err(Error::App(_))));
    }

    #[test]
    fn scans_extra_fields_for_errors() {
        assert_eq!(
            csv("a\n1,\"x\"bad", Limits::default())
                .unwrap_err()
                .to_string(),
            "Error at \"csv\" (line 2, column 6):\nunexpected 'b'\nexpecting white space or end of input"
        );
    }

    #[test]
    fn reports_empty_quoted_record_and_trailing_input() {
        for (input, expected) in [
            (
                "\"\"",
                "Error at \"csv\" (line 1, column 3):\nunexpected '\\n'",
            ),
            (
                "a,b\n\n1,2",
                "Error at \"csv\" (line 3, column 1):\nunexpected '1'\nexpecting end of input",
            ),
            (
                "\"a",
                "Error at \"csv\" (line 3, column 1):\nunexpected end of input",
            ),
        ] {
            let error = csv(input, Limits::default()).unwrap_err();
            assert_eq!(error.exit_code(), 64);
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn wide_and_ragged_records_fit_on_a_two_mebibyte_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let input = format!("a{}\n1{}\n2", ",a".repeat(8_000), ",2".repeat(32_000));
                let mut limits = Limits {
                    max_table_cells: 8_000,
                    ..Limits::default()
                };
                assert!(csv(&input, limits).is_ok());
                limits.max_table_cells -= 1;
                assert!(matches!(csv(&input, limits), Err(Error::App(_))));
                limits.max_input_size = 8;
                assert!(matches!(csv(&input, limits), Err(Error::App(_))));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn scan_records_normalizes_line_breaks_in_quoted_fields() {
        let options = CsvOptions {
            delimiter: b',',
            quote: Some(b'"'),
            keep_space: false,
        };
        let input = "\"north\rsouth\",\"a\r\"\"b\r\nc\n\"\r";
        let mut rows = Vec::new();
        scan_records(input, options, 2, |fields| {
            rows.push(fields.iter().map(|f| f.to_string()).collect::<Vec<_>>());
            Ok(ControlFlow::Continue(()))
        })
        .unwrap();
        assert_eq!(rows, [["north\nsouth", "a\n\"b\nc\n"]]);
    }

    #[test]
    fn scan_records_stops_early_handles_crlf_and_preserves_ragged_rows() {
        let options = CsvOptions {
            delimiter: b',',
            quote: Some(b'"'),
            keep_space: false,
        };
        let input = "a,b,c\r\n1,2,3,4\r\n\"x\r\ny\",\"q\"\"r\",5\r\n\"broken";
        let mut rows: Vec<Vec<String>> = Vec::new();
        scan_records(input, options, 16, |fields| {
            rows.push(fields.iter().map(|f| f.to_string()).collect());
            if rows.len() == 3 {
                Ok(ControlFlow::Break(()))
            } else {
                Ok(ControlFlow::Continue(()))
            }
        })
        .unwrap();
        assert_eq!(
            rows,
            vec![
                vec!["a", "b", "c"],
                vec!["1", "2", "3", "4"],
                vec!["x\ny", "q\"r", "5"],
            ]
        );

        let err =
            scan_records("1,2,3,4,5\n", options, 3, |_| Ok(ControlFlow::Continue(()))).unwrap_err();
        assert!(err.to_string().contains("limit"), "{err}");
    }
}
