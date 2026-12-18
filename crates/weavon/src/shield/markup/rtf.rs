use crate::shield::color::Rgb;
use crate::shield::rules::{self, Rule};
use crate::shield::{Sink, Site, windows_1252};

use super::Words;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Word {
    Unicode,
    Fallback,
    Paragraph,
    Character(char),
    Hidden,
    Plain,
    FontSize,
    Color,
    Background,
    ColorTable,
    Red,
    Green,
    Blue,
    Annotation,
    Field,
    ShapeInstruction,
    ShapeText,
    Object,
}

const WORD_NAMES: Words = Words(
    "u uc par sect page line row cell tab emdash endash bullet lquote rquote ldblquote rdblquote v webhidden deleted plain fs cf cb highlight chcbpat colortbl red green blue annotation fldinst shpinst shptxt object objdata",
);

const _: () = assert!(WORD_NAMES.count() == Word::ALL.len());

impl Word {
    const ALL: [Word; 35] = {
        use Word::*;
        [
            Unicode,
            Fallback,
            Paragraph,
            Paragraph,
            Paragraph,
            Character('\n'),
            Character('\n'),
            Character('\n'),
            Character('\t'),
            Character('\u{2014}'),
            Character('\u{2013}'),
            Character('\u{2022}'),
            Character('\u{2018}'),
            Character('\u{2019}'),
            Character('\u{201C}'),
            Character('\u{201D}'),
            Hidden,
            Hidden,
            Hidden,
            Plain,
            FontSize,
            Color,
            Background,
            Background,
            Background,
            ColorTable,
            Red,
            Green,
            Blue,
            Annotation,
            Field,
            ShapeInstruction,
            ShapeText,
            Object,
            Object,
        ]
    };

    fn named(name: &str) -> Option<Word> {
        Word::ALL.get(WORD_NAMES.position(name)?).copied()
    }
}

const SKIP: Words = Words(
    "fonttbl stylesheet pict themedata colorschememapping datastore latentstyles listtable listoverridetable rsidtbl xmlnstbl generator pgdsctbl filetbl revtbl nonshppict shppict sp atnid atnauthor bkmkstart bkmkend fldtype mmathPr wgrffmtfilter listtext pntext pntxta pntxtb falt panose",
);

const INFO: Words = Words(
    "info title subject author operator keywords comment doccomm company category manager hlinkbase userprops",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    Text,
    Skip,
    Ignored,
    Info,
    Annotation,
    Field,
    ColorTable,
}

#[derive(Debug, Clone, Copy)]
struct State {
    destination: Destination,
    hidden: bool,
    /// The font size in half points.
    size: u32,
    color: usize,
    background: usize,
    /// The count of characters after `\u` that the reader skips. The
    /// control word `\ucN` sets it.
    fallback: usize,
}

impl State {
    fn reset_characters(&mut self) {
        self.hidden = false;
        self.size = 24;
        self.color = 0;
        self.background = 0;
    }
}

struct Run {
    rule: Option<Rule>,
    start: usize,
    end: usize,
    text: String,
    escaped: bool,
}

pub(super) fn scan(sink: &mut Sink<'_>, text: &str, base: &Site) {
    let mut reader = Reader {
        sink,
        base,
        text,
        colors: vec![None],
        color_parts: None,
        stack: Vec::new(),
        state: State {
            destination: Destination::Text,
            hidden: false,
            size: 24,
            color: 0,
            background: 0,
            fallback: 1,
        },
        run: None,
        skip: 0,
        high_surrogate: None,
        too_deep: false,
        has_object: false,
    };
    reader.read();
    reader.flush();
}

struct Reader<'s, 'o, 'b, 't> {
    sink: &'s mut Sink<'o>,
    base: &'b Site,
    text: &'t str,
    /// The color table. `None` is the automatic color.
    colors: Vec<Option<Rgb>>,
    color_parts: Option<[u8; 3]>,
    stack: Vec<State>,
    state: State,
    run: Option<Run>,
    /// The count of fallback characters that the reader still skips.
    skip: usize,
    high_surrogate: Option<u16>,
    too_deep: bool,
    has_object: bool,
}

impl Reader<'_, '_, '_, '_> {
    fn read(&mut self) {
        let bytes = self.text.as_bytes();
        let mut at = 0;
        let mut optional = false;
        while let Some(&byte) = bytes.get(at) {
            match byte {
                b'{' => {
                    if self.stack.len() >= self.sink.options.limits.max_nesting_depth {
                        if !self.too_deep {
                            self.too_deep = true;
                            self.sink.incomplete(
                                &self.base.sub(at, at + 1),
                                "The RTF groups nest deeper than the limit, so the scan did not read the deepest groups.".to_owned(),
                            );
                        }
                    } else {
                        self.stack.push(self.state);
                    }
                    at += 1;
                }
                b'}' => {
                    let closed = self.state.destination;
                    if let Some(state) = self.stack.pop() {
                        self.state = state;
                    }
                    if closed != self.state.destination
                        || matches!(
                            closed,
                            Destination::Ignored | Destination::Info | Destination::Annotation
                        )
                    {
                        self.flush();
                    }
                    at += 1;
                }
                b'\\' => {
                    let (next, star) = self.control(at, optional);
                    optional = star;
                    at = next;
                    continue;
                }
                b'\r' | b'\n' => at += 1,
                _ => {
                    let c = self
                        .text
                        .get(at..)
                        .and_then(|rest| rest.chars().next())
                        .unwrap_or(' ');
                    self.character(at, at + c.len_utf8(), c, false);
                    at += c.len_utf8();
                }
            }
            optional = false;
        }
    }

    fn control(&mut self, at: usize, optional: bool) -> (usize, bool) {
        let bytes = self.text.as_bytes();
        let Some(&first) = bytes.get(at + 1) else {
            return (at + 1, false);
        };
        if !first.is_ascii_alphabetic() {
            let width = self
                .text
                .get(at + 1..)
                .and_then(|rest| rest.chars().next())
                .map_or(1, char::len_utf8);
            let end = at + 1 + width;
            match first {
                b'*' => return (end, true),
                b'\'' => {
                    let hex = self.text.get(at + 2..at + 4).unwrap_or("");
                    if let Ok(value) = u8::from_str_radix(hex, 16) {
                        self.character(at, at + 4, windows_1252(value), true);
                        return (at + 4, false);
                    }
                }
                b'~' => self.character(at, end, '\u{A0}', true),
                b'_' => self.character(at, end, '\u{2011}', true),
                b'{' | b'}' | b'\\' => self.character(at, end, char::from(first), false),
                b'\n' | b'\r' => self.character(at, end, '\n', false),
                _ => {}
            }
            return (end, false);
        }
        let name_len = bytes.get(at + 1..).map_or(0, |rest| {
            rest.iter().take_while(|b| b.is_ascii_alphabetic()).count()
        });
        let name_end = at + 1 + name_len;
        let sign = usize::from(bytes.get(name_end) == Some(&b'-'));
        let digits = bytes.get(name_end + sign..).map_or(0, |rest| {
            rest.iter().take_while(|b| b.is_ascii_digit()).count()
        });
        let number_end = name_end + sign + digits;
        let number = if digits == 0 {
            None
        } else {
            self.text
                .get(name_end..number_end)
                .and_then(|value| value.parse::<i64>().ok())
        };
        let mut end = number_end;
        if bytes.get(end) == Some(&b' ') {
            end += 1;
        }
        let name = self.text.get(at + 1..name_end).unwrap_or("");
        if name == "bin" {
            let length = number.and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
            return (end.saturating_add(length).min(self.text.len()), false);
        }
        self.word(name, number, optional, at, end);
        (end, false)
    }

    fn word(&mut self, name: &str, number: Option<i64>, optional: bool, at: usize, end: usize) {
        let flag = number.is_none_or(|n| n != 0);
        let index = number.and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        match Word::named(name) {
            Some(Word::Unicode) => {
                let value = number.unwrap_or(0);
                let unit =
                    u16::try_from(if value < 0 { value + 65_536 } else { value }).unwrap_or(0xFFFD);
                self.unicode(at, end, unit);
                self.skip = self.state.fallback;
            }
            Some(Word::Fallback) => self.state.fallback = index,
            Some(Word::Paragraph) => {
                self.character(at, end, '\n', false);
                if self.state.destination == Destination::Text {
                    self.flush();
                }
            }
            Some(Word::Character(c)) => self.character(at, end, c, false),
            Some(Word::Hidden) => self.state.hidden = flag,
            Some(Word::Plain) => self.state.reset_characters(),
            Some(Word::FontSize) => self.state.size = u32::try_from(index).unwrap_or(24),
            Some(Word::Color) => self.state.color = index,
            Some(Word::Background) => self.state.background = index,
            Some(Word::ColorTable) => {
                self.state.destination = Destination::ColorTable;
                self.colors.clear();
                self.color_parts = None;
            }
            Some(part @ (Word::Red | Word::Green | Word::Blue))
                if self.state.destination == Destination::ColorTable =>
            {
                let [red, green, blue] = self.color_parts.get_or_insert([0; 3]);
                let slot = match part {
                    Word::Red => red,
                    Word::Green => green,
                    _ => blue,
                };
                *slot = u8::try_from(index).unwrap_or(255);
            }
            Some(Word::Annotation) => self.state.destination = Destination::Annotation,
            Some(Word::Field) => self.state.destination = Destination::Field,
            Some(Word::ShapeInstruction) => {}
            Some(Word::ShapeText) if self.state.destination != Destination::Skip => {
                self.state.destination = Destination::Text;
            }
            Some(Word::Object) => {
                self.state.destination = Destination::Skip;
                if !self.has_object {
                    self.has_object = true;
                    self.sink.incomplete(
                        &self.base.sub(at, end),
                        "The RTF file has an embedded object, and the scan does not read embedded objects.".to_owned(),
                    );
                }
            }
            _ if SKIP.contains(name) => self.state.destination = Destination::Skip,
            _ if INFO.contains(name) && self.state.destination != Destination::Skip => {
                self.state.destination = Destination::Info;
            }
            _ if optional && self.state.destination != Destination::Skip => {
                self.state.destination = Destination::Ignored;
            }
            _ => {}
        }
    }

    fn unicode(&mut self, at: usize, end: usize, unit: u16) {
        if (0xD800..0xDC00).contains(&unit) {
            self.high_surrogate = Some(unit);
            return;
        }
        let units = [self.high_surrogate.take(), Some(unit)];
        for c in char::decode_utf16(units.into_iter().flatten()) {
            self.character(at, end, c.unwrap_or(char::REPLACEMENT_CHARACTER), true);
        }
    }

    fn character(&mut self, start: usize, end: usize, c: char, escaped: bool) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        let rule = match self.state.destination {
            Destination::Skip => return,
            Destination::ColorTable => {
                if c == ';' {
                    let color = self
                        .color_parts
                        .take()
                        .map(|[red, green, blue]| Rgb::from_bytes(red, green, blue));
                    self.colors.push(color);
                }
                return;
            }
            Destination::Info => Some(rules::OFFICE_META),
            Destination::Annotation => Some(rules::OFFICE_COMMENT),
            Destination::Field => Some(rules::OFFICE_ATTR),
            Destination::Ignored => Some(rules::RTF_HIDDEN),
            Destination::Text if self.hides() => Some(rules::RTF_HIDDEN),
            Destination::Text => None,
        };
        let same = self.run.as_ref().is_some_and(|run| run.rule == rule);
        if !same {
            self.flush();
        }
        let run = self.run.get_or_insert_with(|| Run {
            rule,
            start,
            end,
            text: String::new(),
            escaped: false,
        });
        run.end = end;
        run.text.push(c);
        run.escaped |= escaped;
    }

    fn hides(&self) -> bool {
        let entry = |index: usize| self.colors.get(index).copied().flatten();
        let background = match self.state.background {
            0 => None,
            index => entry(index),
        };
        self.state.hidden
            || self.state.size <= 3
            || entry(self.state.color)
                .is_some_and(|color| color.hides_on(background.unwrap_or(Rgb::WHITE)))
    }

    fn flush(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        if !run.text.chars().any(char::is_alphanumeric) {
            return;
        }
        let site = self.base.sub(run.start, run.end);
        if run.escaped {
            self.sink.unicode_decoded(&site, &run.text);
        }
        match run.rule {
            Some(rule) => self.sink.hidden_text(rule, &site, &run.text),
            None => self.sink.visible_text(&site, &run.text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Word;

    #[test]
    fn each_control_word_name_has_its_meaning() {
        for (name, want) in [
            ("u", Word::Unicode),
            ("page", Word::Paragraph),
            ("line", Word::Character('\n')),
            ("rdblquote", Word::Character('\u{201D}')),
            ("deleted", Word::Hidden),
            ("chcbpat", Word::Background),
            ("blue", Word::Blue),
            ("objdata", Word::Object),
        ] {
            assert_eq!(Word::named(name), Some(want), "{name}");
        }
    }
}
