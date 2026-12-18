use std::cell::Cell;
use std::collections::HashMap;

use weavon_ast::SortCold as _;

use crate::shield::color::{Rgb, parse_css, parse_hex};
use crate::shield::rules::{self, Rule};
use crate::shield::{Sink, Site};

use super::{Words, check_url, mask, visible_paragraphs};

const VERBATIM: Words = Words("verbatim verbatim* Verbatim lstlisting minted alltt");

#[derive(Debug, Clone, Copy, PartialEq)]
enum Command {
    Verb,
    Link,
    IfFalse,
    Begin,
    Phantom,
    TextColor,
    Color,
    Tiny,
    FontSize,
    ScaleBox,
    DefineColor,
    PageColor,
    ColorBox,
    FramedColorBox,
    CellColor,
    BeamerColor,
}

const COMMAND_NAMES: Words = Words(
    "verb url href iffalse begin phantom hphantom vphantom textcolor color tiny fontsize scalebox definecolor pagecolor colorbox fcolorbox cellcolor rowcolor columncolor setbeamercolor",
);

impl Command {
    const ALL: [Command; 21] = {
        use Command::*;
        [
            Verb,
            Link,
            Link,
            IfFalse,
            Begin,
            Phantom,
            Phantom,
            Phantom,
            TextColor,
            Color,
            Tiny,
            FontSize,
            ScaleBox,
            DefineColor,
            PageColor,
            ColorBox,
            FramedColorBox,
            CellColor,
            CellColor,
            CellColor,
            BeamerColor,
        ]
    };

    fn named(name: &str) -> Option<Command> {
        Command::ALL.get(COMMAND_NAMES.position(name)?).copied()
    }
}

enum Region {
    Comment,
    Hidden,
    Code,
    Link,
}

pub(super) fn scan(sink: &mut Sink<'_>, text: &str, base: &Site) {
    let mut walker = Walker {
        text,
        bytes: text.as_bytes(),
        groups: groups(text.as_bytes()),
        brackets: Next::new("]"),
        rows: Next::new("\\\\"),
        lines: Next::new("\n"),
        colors: HashMap::new(),
        page: Rgb::WHITE,
        boxes: Vec::new(),
        regions: Vec::new(),
    };
    walker.walk();
    let mut covered = Vec::new();
    for (region, start, end, body) in &walker.regions {
        let site = base.sub(*start, *end);
        match region {
            Region::Comment => send(sink, rules::MARKUP_COMMENT, &site, text, *body),
            Region::Hidden => send(sink, rules::TEX_HIDDEN, &site, text, *body),
            Region::Code => {
                if let Some(code) = text.get(body.0..body.1) {
                    sink.code_text(&site, code);
                }
            }
            Region::Link => {
                if let Some(url) = text.get(body.0..body.1) {
                    check_url(sink, &site, url, "address of a link", false);
                }
                continue;
            }
        }
        covered.push((*start, *end));
    }
    covered.sort_cold();
    visible_paragraphs(sink, base, &mask(text, &covered));
}

fn send(sink: &mut Sink<'_>, rule: Rule, site: &Site, text: &str, body: (usize, usize)) {
    if let Some(hidden) = text.get(body.0..body.1) {
        sink.hidden_text(rule, site, hidden);
    }
}

fn groups(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut groups = Vec::new();
    let mut open = Vec::new();
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'\\' => index += 1,
            b'{' => {
                open.push(groups.len());
                groups.push((index, bytes.len()));
            }
            b'}' => {
                if let Some(group) = open.pop().and_then(|slot| groups.get_mut(slot)) {
                    group.1 = index;
                }
            }
            _ => {}
        }
        index += 1;
    }
    groups
}

struct Next {
    needle: &'static str,
    last: Cell<Option<(usize, Option<usize>)>>,
}

impl Next {
    const fn new(needle: &'static str) -> Self {
        Self {
            needle,
            last: Cell::new(None),
        }
    }

    fn find(&self, text: &str, from: usize) -> Option<usize> {
        if let Some((start, found)) = self.last.get()
            && start <= from
            && found.is_none_or(|found| found >= from)
        {
            return found;
        }
        let found = text
            .get(from..)
            .and_then(|rest| rest.find(self.needle))
            .map(|offset| from + offset);
        self.last.set(Some((from, found)));
        found
    }
}

#[derive(Clone, Copy)]
struct Group {
    body: (usize, usize),
    end: usize,
}

struct Walker<'t> {
    text: &'t str,
    bytes: &'t [u8],
    groups: Vec<(usize, usize)>,
    brackets: Next,
    rows: Next,
    lines: Next,
    colors: HashMap<&'t str, Rgb>,
    page: Rgb,
    boxes: Vec<(usize, Rgb)>,
    regions: Vec<(Region, usize, usize, (usize, usize))>,
}

impl<'t> Walker<'t> {
    fn walk(&mut self) {
        let mut at = 0;
        while let Some(&byte) = self.bytes.get(at) {
            at = match byte {
                b'%' => self.comment(at),
                b'\\' => self.command(at),
                _ => at + 1,
            };
        }
    }

    fn comment(&mut self, at: usize) -> usize {
        let line_end = self.line_end(at);
        let text_start = at + 1;
        let line = self.text.get(text_start..line_end).unwrap_or("");
        let end = text_start + line.trim_end_matches('\r').len();
        match self.regions.last_mut() {
            Some((Region::Comment, _, last_end, body))
                if self
                    .text
                    .get(*last_end..at)
                    .is_some_and(|gap| gap.trim().is_empty()) =>
            {
                *last_end = end;
                body.1 = end;
            }
            _ => self
                .regions
                .push((Region::Comment, at, end, (text_start, end))),
        }
        line_end
    }

    fn line_end(&self, at: usize) -> usize {
        self.lines.find(self.text, at).unwrap_or(self.text.len())
    }

    fn name_end(&self, start: usize) -> usize {
        start
            + self.bytes.get(start..).map_or(0, |rest| {
                rest.iter().take_while(|b| b.is_ascii_alphabetic()).count()
            })
    }

    fn command(&mut self, at: usize) -> usize {
        let name_start = at + 1;
        let after = self.name_end(name_start);
        let Some(command) = self.text.get(name_start..after).and_then(Command::named) else {
            return after.max(name_start + 1);
        };
        match command {
            Command::Verb => self.verb(after),
            Command::Link => self.push_group(Region::Link, at, after).unwrap_or(after),
            Command::IfFalse => self.iffalse(at, after),
            Command::Begin => self.begin(at, after),
            Command::Phantom => self.push_group(Region::Hidden, at, after).unwrap_or(after),
            Command::TextColor => self.textcolor(at, after),
            Command::Color => self.color_switch(at, after),
            Command::Tiny => self.switch(at, after),
            Command::FontSize => self.fontsize(at, after),
            Command::ScaleBox => self.scalebox(at, after),
            Command::DefineColor => self.definecolor(after),
            Command::PageColor => {
                let (color, end) = self.color_argument(after);
                if let Some(color) = color {
                    self.page = color;
                }
                end
            }
            Command::ColorBox => self.colorbox(false, after),
            Command::FramedColorBox => self.colorbox(true, after),
            Command::CellColor => {
                let (color, end) = self.color_argument(after);
                if let Some(color) = color {
                    let row_end = self
                        .rows
                        .find(self.text, end)
                        .unwrap_or_else(|| self.line_end(end));
                    self.boxes.push((row_end, color));
                }
                end
            }
            Command::BeamerColor => self.beamer_color(after),
        }
    }

    fn skip_space(&self, mut at: usize) -> usize {
        while self.bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        at
    }

    fn group(&self, at: usize) -> Option<Group> {
        let index = self
            .groups
            .binary_search_by_key(&at, |&(open, _)| open)
            .ok()?;
        let &(open, close) = self.groups.get(index)?;
        Some(Group {
            body: (open + 1, close),
            end: (close + 1).min(self.text.len()),
        })
    }

    fn push_group(&mut self, region: Region, command: usize, after: usize) -> Option<usize> {
        let group = self.group(self.skip_space(after))?;
        self.regions.push((region, command, group.end, group.body));
        Some(group.end)
    }

    fn argument(&self, at: usize) -> Option<(&'t str, usize)> {
        let group = self.group(self.skip_space(at))?;
        let body = self.text.get(group.body.0..group.body.1)?;
        Some((body, group.end))
    }

    fn optional(&self, at: usize) -> (Option<&str>, usize) {
        let start = self.skip_space(at);
        if self.bytes.get(start) != Some(&b'[') {
            return (None, at);
        }
        match self.brackets.find(self.text, start + 1) {
            Some(close) => (self.text.get(start + 1..close), close + 1),
            None => (None, at),
        }
    }

    fn group_end(&self, at: usize) -> usize {
        let mut depth = 0usize;
        let mut index = at;
        while let Some(&byte) = self.bytes.get(index) {
            match byte {
                b'\\'
                    if depth == 0
                        && self
                            .text
                            .get(index..)
                            .is_some_and(|rest| rest.starts_with("\\end{")) =>
                {
                    return index;
                }
                b'\\' => index += 1,
                b'{' => depth += 1,
                b'}' if depth == 0 => return index,
                b'}' => depth -= 1,
                _ => {}
            }
            index += 1;
        }
        self.text.len()
    }

    fn verb(&self, after: usize) -> usize {
        let start = if self.bytes.get(after) == Some(&b'*') {
            after + 1
        } else {
            after
        };
        let Some(&delimiter) = self.bytes.get(start) else {
            return start;
        };
        self.bytes
            .get(start + 1..)
            .and_then(|rest| rest.iter().position(|&b| b == delimiter || b == b'\n'))
            .map_or(self.text.len(), |offset| start + 2 + offset)
    }

    fn iffalse(&mut self, at: usize, after: usize) -> usize {
        let mut depth = 1usize;
        let mut index = after;
        while let Some(offset) = self
            .bytes
            .get(index..)
            .and_then(|rest| rest.iter().position(|&b| b == b'\\'))
        {
            let start = index + offset + 1;
            let end = self.name_end(start);
            let word = self.text.get(start..end).unwrap_or("");
            index = end.max(start + 1);
            if word == "fi" {
                depth -= 1;
                if depth == 0 {
                    self.regions
                        .push((Region::Comment, at, index, (after, start - 1)));
                    return index;
                }
            } else if word.starts_with("if") {
                depth += 1;
            }
        }
        self.regions.push((
            Region::Comment,
            at,
            self.text.len(),
            (after, self.text.len()),
        ));
        self.text.len()
    }

    fn begin(&mut self, at: usize, after: usize) -> usize {
        let Some((name, body_start)) = self.argument(after) else {
            return after;
        };
        let comment = name == "comment";
        if !comment && !VERBATIM.contains(name) {
            return body_start;
        }
        let close = format!("\\end{{{name}}}");
        let (body_end, end) = self
            .text
            .get(body_start..)
            .and_then(|rest| rest.find(&close))
            .map_or((self.text.len(), self.text.len()), |offset| {
                (body_start + offset, body_start + offset + close.len())
            });
        let region = if comment {
            Region::Comment
        } else {
            Region::Code
        };
        self.regions.push((region, at, end, (body_start, body_end)));
        end
    }

    fn color_argument(&self, at: usize) -> (Option<Rgb>, usize) {
        let (model, after_model) = self.optional(at);
        match self.argument(after_model) {
            Some((spec, end)) => (self.resolve(model, spec), end),
            None => (None, after_model),
        }
    }

    fn background(&mut self, at: usize) -> Rgb {
        while self.boxes.last().is_some_and(|(end, _)| *end <= at) {
            self.boxes.pop();
        }
        self.boxes.last().map_or(self.page, |(_, color)| *color)
    }

    fn textcolor(&mut self, at: usize, after: usize) -> usize {
        let (color, after_color) = self.color_argument(after);
        let background = self.background(at);
        if color.is_some_and(|color| color.hides_on(background))
            && let Some(end) = self.push_group(Region::Hidden, at, after_color)
        {
            return end;
        }
        after_color
    }

    fn color_switch(&mut self, at: usize, after: usize) -> usize {
        let (color, after_color) = self.color_argument(after);
        let background = self.background(at);
        if color.is_some_and(|color| color.hides_on(background)) {
            return self.switch(at, after_color);
        }
        after_color
    }

    fn switch(&mut self, at: usize, after: usize) -> usize {
        let end = self.group_end(after);
        self.regions.push((Region::Hidden, at, end, (after, end)));
        end
    }

    fn fontsize(&mut self, at: usize, after: usize) -> usize {
        let Some((size, end)) = self.argument(after) else {
            return after;
        };
        let end = self.argument(end).map_or(end, |(_, end)| end);
        let size = size.trim();
        let digits = size
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .and_then(|unit| size.get(..unit))
            .unwrap_or(size);
        if digits.parse::<f32>().is_ok_and(|points| points <= 1.5) {
            return self.switch(at, end);
        }
        end
    }

    fn scalebox(&mut self, at: usize, after: usize) -> usize {
        let Some((horizontal, end)) = self.argument(after) else {
            return after;
        };
        let (vertical, end) = self.optional(end);
        let flat = |factor: Option<&str>| {
            factor
                .and_then(|factor| factor.trim().parse::<f32>().ok())
                .is_some_and(|factor| factor.abs() <= 0.1)
        };
        if (flat(Some(horizontal)) || flat(vertical))
            && let Some(group_end) = self.push_group(Region::Hidden, at, end)
        {
            return group_end;
        }
        end
    }

    fn definecolor(&mut self, after: usize) -> usize {
        let Some((name, after_name)) = self.argument(after) else {
            return after;
        };
        let Some((model, after_model)) = self.argument(after_name) else {
            return after_name;
        };
        let Some((spec, end)) = self.argument(after_model) else {
            return after_model;
        };
        if let Some(color) = self.resolve(Some(model), spec) {
            self.colors.insert(name.trim(), color);
        }
        end
    }

    fn colorbox(&mut self, framed: bool, after: usize) -> usize {
        let (model, mut at) = self.optional(after);
        if framed {
            at = self.argument(at).map_or(at, |(_, end)| end);
        }
        let Some((spec, after_spec)) = self.argument(at) else {
            return at;
        };
        if let (Some(color), Some(group)) = (
            self.resolve(model, spec),
            self.group(self.skip_space(after_spec)),
        ) {
            self.boxes.push((group.end, color));
        }
        after_spec
    }

    fn beamer_color(&mut self, after: usize) -> usize {
        let Some((element, after_element)) = self.argument(after) else {
            return after;
        };
        let Some((settings, end)) = self.argument(after_element) else {
            return after_element;
        };
        if element.trim() == "background canvas" {
            let background = settings
                .split(',')
                .find_map(|setting| setting.trim().strip_prefix("bg="));
            if let Some(color) = background.and_then(|spec| self.resolve(None, spec)) {
                self.page = color;
            }
        }
        end
    }

    fn resolve(&self, model: Option<&str>, spec: &str) -> Option<Rgb> {
        let spec = spec.trim();
        let Some(model) = model else {
            return self.mix(spec);
        };
        let mut numbers = Vec::new();
        for part in spec.split([',', ' ']) {
            if let Ok(number) = part.parse::<f32>() {
                numbers.push(number);
            }
        }
        match (model.trim(), numbers.as_slice()) {
            ("HTML", _) => parse_hex(spec),
            ("rgb", &[red, green, blue]) => Some(Rgb::new(red, green, blue)),
            ("RGB", &[red, green, blue]) => {
                Some(Rgb::new(red / 255.0, green / 255.0, blue / 255.0))
            }
            ("gray", &[level]) => Some(Rgb::new(level, level, level)),
            ("cmyk", &[cyan, magenta, yellow, black]) => Some(Rgb::new(
                (1.0 - cyan) * (1.0 - black),
                (1.0 - magenta) * (1.0 - black),
                (1.0 - yellow) * (1.0 - black),
            )),
            _ => None,
        }
    }

    fn mix(&self, spec: &str) -> Option<Rgb> {
        let named = |name: &str| {
            let name = name.trim();
            self.colors.get(name).copied().or_else(|| parse_css(name))
        };
        let mut parts = spec.split('!');
        let mut color = named(parts.next()?)?;
        while let Some(percent) = parts.next() {
            let share = percent.trim().parse::<f32>().ok()? / 100.0;
            let other = match parts.next() {
                Some(name) => named(name)?,
                None => Rgb::WHITE,
            };
            color = color.with_alpha(share).over(other);
        }
        Some(color)
    }
}

#[cfg(test)]
mod tests {
    use super::{COMMAND_NAMES, Command};

    #[test]
    fn each_command_name_has_its_meaning() {
        assert_eq!(COMMAND_NAMES.0.split(' ').count(), Command::ALL.len());
        for (name, want) in [
            ("verb", Command::Verb),
            ("href", Command::Link),
            ("vphantom", Command::Phantom),
            ("fcolorbox", Command::FramedColorBox),
            ("columncolor", Command::CellColor),
            ("setbeamercolor", Command::BeamerColor),
        ] {
            assert_eq!(Command::named(name), Some(want), "{name}");
        }
    }
}
