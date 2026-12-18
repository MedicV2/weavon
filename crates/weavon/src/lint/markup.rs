use weavon_ast::slicing::SliceExt as _;

const TICK_SLOTS: usize = 12;
const SLOTS: usize = TICK_SLOTS + 5;

#[derive(Clone, Copy)]
enum Close {
    Ticks(usize),
    /// `$` after a character that is not white space and before a
    /// character that is not a digit.
    Dollar,
    Dollars,
    Byte(u8),
}

impl Close {
    fn slot(self) -> usize {
        match self {
            Close::Ticks(n) => n.min(TICK_SLOTS) - 1,
            Close::Dollar => TICK_SLOTS,
            Close::Dollars => TICK_SLOTS + 1,
            Close::Byte(b']') => TICK_SLOTS + 2,
            Close::Byte(b')') => TICK_SLOTS + 3,
            Close::Byte(_) => TICK_SLOTS + 4,
        }
    }
}

pub(super) struct Markup<'a> {
    source: &'a str,
    no_close_before: [usize; SLOTS],
}

impl<'a> Markup<'a> {
    pub(super) fn new(source: &'a str) -> Self {
        Markup {
            source,
            no_close_before: [0; SLOTS],
        }
    }

    pub(super) fn end(&mut self, at: usize) -> Option<usize> {
        let bytes = self.source.as_bytes();
        let rest = bytes.at(at..);
        let next = rest.get(1).copied();
        let run = |c: u8| rest.iter().take_while(|&&b| b == c).count();
        match rest.copy_at(0) {
            c @ (b'`' | b'~') if may_open_fence(bytes, at) && run(c) >= 3 => {
                Some(fence_end(self.source, at, c, run(c)))
            }
            b'`' => {
                let n = run(b'`');
                Some(
                    self.close_in_paragraph(at + n, Close::Ticks(n))
                        .unwrap_or(at + n),
                )
            }
            b'$' if next == Some(b'$') => Some(
                self.close_in_paragraph(at + 2, Close::Dollars)
                    .unwrap_or(at + 2),
            ),
            b'$' if next.is_some_and(|b| !b.is_ascii_whitespace()) => {
                self.close_in_paragraph(at + 1, Close::Dollar)
            }
            b'<' if rest.starts_with(b"<!--") => Some(
                self.source[at + 4..]
                    .find("-->")
                    .map_or(bytes.len(), |end| at + end + 7),
            ),
            b'!' if next == Some(b'[') => self
                .close_in_paragraph(at + 2, Close::Byte(b']'))
                .map(|end| end - 1),
            b']' if next == Some(b'(') => {
                let mut from = at + 2;
                if bytes.get(from) == Some(&b'<') {
                    from = self.close_in_paragraph(from + 1, Close::Byte(b'>'))?;
                }
                self.close_in_paragraph(from, Close::Byte(b')'))
            }
            _ => None,
        }
    }

    fn close_in_paragraph(&mut self, from: usize, close: Close) -> Option<usize> {
        let slot = close.slot();
        if from < self.no_close_before.copy_at(slot) {
            return None;
        }
        let bytes = self.source.as_bytes();
        let mut at = from;
        let mut blank = false;
        while let Some(&byte) = bytes.get(at) {
            let width = match close {
                Close::Ticks(_) if byte == b'`' => {
                    bytes.at(at..).iter().take_while(|&&b| b == b'`').count()
                }
                Close::Dollars if bytes.at(at..).starts_with(b"$$") => 2,
                Close::Dollar
                    if byte == b'$'
                        && !bytes.at(at - 1).is_ascii_whitespace()
                        && !bytes.get(at + 1).is_some_and(u8::is_ascii_digit) =>
                {
                    1
                }
                Close::Byte(end) if byte == end => 1,
                _ => 0,
            };
            if width > 0 && !matches!(close, Close::Ticks(n) if n != width) {
                return Some(at + width);
            }
            match byte {
                b'\n' if blank => break,
                b'\n' => blank = true,
                b' ' | b'\t' | b'\r' => {}
                _ => blank = false,
            }
            at += width.max(1);
        }
        self.no_close_before[slot] = at;
        None
    }
}

pub(super) fn front_matter_end(source: &str) -> usize {
    let mut end = 0;
    for (index, line) in source.split_inclusive('\n').enumerate() {
        end += line.len();
        let line = line.trim_end();
        if index == 0 && line != "---" {
            return 0;
        }
        if index > 0 && (line == "---" || line == "...") {
            return end;
        }
    }
    0
}

fn may_open_fence(bytes: &[u8], at: usize) -> bool {
    let mut start = at;
    while start > 0 && at - start < 4 && bytes.copy_at(start - 1) == b' ' {
        start -= 1;
    }
    at - start < 4 && (start == 0 || bytes.copy_at(start - 1) == b'\n')
}

fn fence_end(source: &str, at: usize, c: u8, n: usize) -> usize {
    let mut end = at;
    for (index, line) in source.at(at..).split_inclusive('\n').enumerate() {
        end += line.len();
        let fence = line.trim_start_matches(' ');
        let run = fence.bytes().take_while(|&b| b == c).count();
        if index > 0
            && line.len() - fence.len() < 4
            && run >= n
            && fence.at(run..).trim().is_empty()
        {
            break;
        }
    }
    end
}
