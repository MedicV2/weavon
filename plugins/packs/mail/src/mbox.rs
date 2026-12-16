//! mbox files (RFC 4155), with messages after `From ` separator lines.
//!
//! A separator is a line that starts with `From ` at the start of the file
//! or after an empty line. The reader scans the input in windows, so it
//! holds one message at a time. In each message, a line that starts with
//! `>From `, `>>From ` and so on loses one `>`, the quoting of the mboxrd
//! form.

use weavon_core::byte_source::ByteSource;

use crate::model::Mail;
use crate::source::{read_exact, read_vec};
use crate::{MAX_MESSAGE_BYTES, MAX_MESSAGES, MailError, rfc5322};

pub(crate) const SEPARATOR: &[u8] = b"From ";

const WINDOW: usize = 64 << 10;
const CARRY: usize = b"\n\r\n".len() + SEPARATOR.len();
const MAX_SEPARATOR_LINE: u64 = 4 << 10;

pub(crate) fn for_each_message(
    source: &dyn ByteSource,
    emit: &mut dyn FnMut(Mail) -> Result<(), MailError>,
) -> Result<(), MailError> {
    let mut messages = Messages {
        source,
        emit,
        start: None,
        count: 0,
    };
    let len = source.len();
    let mut window = Vec::with_capacity(WINDOW + CARRY);
    let mut window_start = 0u64;
    let mut next = 0u64;
    messages.separator(0)?;
    while next < len {
        let carried = window.len();
        let size = usize::try_from(len - next).map_or(WINDOW, |rest| rest.min(WINDOW));
        window.resize(carried + size, 0);
        read_exact(source, next, window.get_mut(carried..).unwrap_or_default())?;
        next += size as u64;
        for at in separators(&window, carried) {
            messages.separator(window_start + at as u64)?;
        }
        let keep = window.len().saturating_sub(CARRY);
        window.drain(..keep);
        window_start += keep as u64;
    }
    messages.end(len)
}

fn separators(window: &[u8], carried: usize) -> impl Iterator<Item = usize> + '_ {
    window
        .iter()
        .enumerate()
        .filter(|&(_, &byte)| byte == b'\n')
        .map(|(newline, _)| newline + 1)
        .filter(move |&start| {
            let line = window.get(start..start + SEPARATOR.len());
            let before = window.get(..start - 1).unwrap_or_default();
            start + SEPARATOR.len() > carried
                && line == Some(SEPARATOR)
                && (before.ends_with(b"\n") || before.ends_with(b"\n\r"))
        })
}

struct Messages<'a> {
    source: &'a dyn ByteSource,
    emit: &'a mut dyn FnMut(Mail) -> Result<(), MailError>,
    start: Option<u64>,
    count: usize,
}

impl Messages<'_> {
    fn separator(&mut self, at: u64) -> Result<(), MailError> {
        self.end(at)?;
        let mut line = [0; 1 << 8];
        let mut offset = at;
        loop {
            let len = (self.source.len() - offset).min(line.len() as u64);
            if offset - at > MAX_SEPARATOR_LINE {
                return Err(MailError::Malformed);
            }
            let chunk = line.get_mut(..len as usize).unwrap_or_default();
            read_exact(self.source, offset, chunk)?;
            if let Some(newline) = chunk.iter().position(|&byte| byte == b'\n') {
                self.start = Some(offset + newline as u64 + 1);
                return Ok(());
            }
            if chunk.is_empty() {
                self.start = Some(offset);
                return Ok(());
            }
            offset += len;
        }
    }

    fn end(&mut self, at: u64) -> Result<(), MailError> {
        let Some(start) = self.start.take().filter(|&start| start < at) else {
            return Ok(());
        };
        if self.count == MAX_MESSAGES {
            return Err(MailError::Limit);
        }
        self.count += 1;
        let bytes = read_vec(self.source, start, at - start, MAX_MESSAGE_BYTES as u64)?;
        (self.emit)(rfc5322::parse(&unquote(bytes))?)
    }
}

fn unquote(bytes: Vec<u8>) -> Vec<u8> {
    let quoted = |line: &[u8]| {
        let marks = line.iter().take_while(|&&byte| byte == b'>').count();
        marks > 0
            && line
                .get(marks..)
                .is_some_and(|rest| rest.starts_with(SEPARATOR))
    };
    if !bytes.split(|&byte| byte == b'\n').any(quoted) {
        return bytes;
    }
    let mut out = Vec::with_capacity(bytes.len());
    for (index, line) in bytes.split(|&byte| byte == b'\n').enumerate() {
        if index > 0 {
            out.push(b'\n');
        }
        out.extend_from_slice(if quoted(line) { &line[1..] } else { line });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separators_need_an_empty_line_before_them() {
        let window = b"From a\nx\n\nFrom b\nFrom c\n\r\nFrom d\n";
        let found: Vec<usize> = separators(window, 0).collect();
        assert_eq!(found, [10, 26]);
        assert_eq!(&window[10..16], b"From b");
    }

    #[test]
    fn a_separator_is_found_once_across_two_windows() {
        let window = b"x\n\nFrom b\n";
        assert_eq!(separators(window, 4).collect::<Vec<_>>(), [3]);
        assert_eq!(separators(window, 9).count(), 0);
    }

    #[test]
    fn unquote_removes_one_mark() {
        let text = b">From a\n>>From b\n> From c\nFrom d".to_vec();
        assert_eq!(unquote(text), b"From a\n>From b\n> From c\nFrom d");
    }
}
