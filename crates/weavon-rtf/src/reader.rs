mod destinations;

use crate::CrateResult as Result;
use weavon_ast::{
    Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Pandoc, Target,
};
use weavon_core::{Context, LogMessage, MediaItem, ReaderOptions, Sources};

use crate::blocks::{Budget, Flow, ListItem};
use crate::lexer::{self, CodePage, Token};

#[derive(Clone, Copy)]
struct State {
    style: u8,
    hidden: bool,
    uppercase: bool,
    html_rtf: bool,
    font: i64,
    code_page: CodePage,
    fallback: usize,
    para: Paragraph,
}

impl Default for State {
    fn default() -> Self {
        Self {
            style: 0,
            hidden: false,
            uppercase: false,
            html_rtf: false,
            font: 0,
            code_page: CodePage::default(),
            fallback: 1,
            para: Paragraph::default(),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Paragraph {
    level: Option<i64>,
    table: usize,
    list: Option<i64>,
    list_level: usize,
}

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;
const STRIKE: u8 = 8;
const SUPER: u8 = 16;
const SUB: u8 = 32;
const CAPS: u8 = 64;
const MONO: u8 = 128;

#[derive(Default)]
struct Runs {
    root: Vec<Inline>,
    frames: Vec<(u8, Vec<Inline>)>,
    text: String,
    style: u8,
}

impl Runs {
    fn current(&mut self) -> &mut Vec<Inline> {
        self.frames
            .last_mut()
            .map_or(&mut self.root, |(_, items)| items)
    }

    fn close(&mut self) {
        if let Some((flag, items)) = self.frames.pop()
            && !items.is_empty()
        {
            let item = match flag {
                BOLD => Inline::Strong(items),
                ITALIC => Inline::Emph(items),
                UNDERLINE => Inline::Underline(items),
                STRIKE => Inline::Strikeout(items),
                SUPER => Inline::Superscript(items),
                SUB => Inline::Subscript(items),
                _ => Inline::SmallCaps(items),
            };
            self.current().push(item);
        }
    }

    fn flush(&mut self, link: Option<&str>) {
        if self.text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text);
        let mut items = if self.style & MONO != 0 {
            vec![Inline::code(Attr::default(), text.into())]
        } else {
            words(&text)
        };
        if let Some(url) = link
            && !items.is_empty()
        {
            items = vec![Inline::link(Attr::default(), items, Target::new(url, ""))];
        }
        self.current().append(&mut items);
    }

    fn set_style(&mut self, style: u8, link: Option<&str>) {
        if self.style == style {
            return;
        }
        self.flush(link);
        let changed = self.style ^ style;
        let first = 1 << changed.trailing_zeros();
        while self.frames.last().is_some_and(|(flag, _)| *flag >= first) {
            self.close();
        }
        for flag in [BOLD, ITALIC, UNDERLINE, STRIKE, SUPER, SUB, CAPS] {
            if flag >= first && style & flag != 0 {
                self.frames.push((flag, Vec::new()));
            }
        }
        self.style = style;
    }

    fn inline(&mut self, inline: Inline, style: u8, link: Option<&str>) {
        if matches!(inline, Inline::LineBreak) {
            if style & MONO != 0 {
                self.set_style(style, link);
                self.text.push('\n');
            } else {
                self.set_style(0, link);
                self.flush(link);
                self.root.push(inline);
            }
        } else {
            self.set_style(style, link);
            self.flush(link);
            self.current().push(inline);
        }
    }

    fn take(&mut self, link: Option<&str>) -> Vec<Inline> {
        self.flush(link);
        self.set_style(0, link);
        std::mem::take(&mut self.root)
    }
}

fn words(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    let mut start = 0;
    for (index, character) in text.char_indices() {
        if matches!(character, ' ' | '\t') {
            if start != index {
                inlines.push(Inline::Str(weavon_core::shared::text_from(
                    weavon_core::shared::str_range(text, start, index),
                )));
            }
            if !matches!(inlines.last(), Some(Inline::Space)) {
                inlines.push(Inline::Space);
            }
            start = index + character.len_utf8();
        }
    }
    if start < text.len() {
        inlines.push(Inline::Str(weavon_core::shared::text_from(
            weavon_core::shared::str_from(text, start),
        )));
    }
    inlines
}

fn trim(items: &mut Vec<Inline>) {
    if items.first() == Some(&Inline::Space) {
        items.remove(0);
    }
    items.dedup_by(|current, prior| match (&*current, &*prior) {
        (Inline::Space, Inline::Space | Inline::LineBreak) => true,
        (Inline::LineBreak, Inline::Space) => {
            std::mem::swap(current, prior);
            true
        }
        _ => false,
    });
    if matches!(items.last(), Some(Inline::Space | Inline::LineBreak)) {
        items.pop();
    }
}

#[derive(Default)]
struct Output {
    runs: Runs,
    inlines: Vec<Inline>,
    bookmark: Option<String>,
    marker: bool,
    high_surrogate: Option<u16>,
    inline_code: bool,
    para: Paragraph,
    flow: Flow,
    inline_depth: usize,
}

impl Output {
    fn bookmark_part(&mut self, link: Option<&str>) {
        let mut items = self.runs.take(link);
        if let Some(id) = &self.bookmark
            && !items.is_empty()
        {
            self.inlines
                .push(Inline::span(Attr::new(id, vec![], vec![]), items));
        } else {
            self.inlines.append(&mut items);
        }
    }

    fn inlines(&mut self, link: Option<&str>) -> Vec<Inline> {
        self.bookmark_part(link);
        let mut items = std::mem::take(&mut self.inlines);
        trim(&mut items);
        items
    }
}

#[derive(Clone, Copy)]
struct Level {
    kind: i64,
    start: i64,
}

impl Level {
    fn attributes(self) -> Option<ListAttributes> {
        let style = match self.kind {
            0 => ListNumberStyle::Decimal,
            1 => ListNumberStyle::UpperRoman,
            2 => ListNumberStyle::LowerRoman,
            3 => ListNumberStyle::UpperAlpha,
            4 => ListNumberStyle::LowerAlpha,
            23 | 255 => return None,
            _ => ListNumberStyle::DefaultStyle,
        };
        Some(ListAttributes {
            start: self.start,
            style,
            delim: ListNumberDelim::Period,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Style {
    base: Option<i64>,
    outline: Option<i64>,
    table: Option<i64>,
    font: Option<i64>,
    uppercase: Option<bool>,
    hidden: Option<bool>,
    mask: u8,
    flags: u8,
    prefix: Option<(usize, usize)>,
}

fn format_flag(name: &str) -> u8 {
    match name {
        "b" => BOLD,
        "i" => ITALIC,
        "ul" | "ulnone" => UNDERLINE,
        "strike" | "deleted" => STRIKE,
        "super" | "up" => SUPER,
        "sub" | "dn" => SUB,
        "scaps" => CAPS,
        "nosupersub" => SUPER | SUB,
        _ => 0,
    }
}

fn format_enabled(name: &str, value: i64) -> bool {
    !matches!(name, "ulnone" | "nosupersub") && value != 0
}

#[derive(Default)]
struct Definitions {
    fonts: Vec<i64>,
    styles: Vec<(i64, Style)>,
    resolved: Vec<(i64, Style)>,
    lists: Vec<(i64, Vec<Level>)>,
    overrides: Vec<(i64, (i64, Option<i64>))>,
    legacy: Vec<(i64, Level)>,
}

fn vec_map_set<K: PartialEq, V>(map: &mut Vec<(K, V)>, key: K, val: V) {
    if let Some((_, existing)) = map.iter_mut().find(|(k, _)| *k == key) {
        *existing = val;
    } else {
        map.push((key, val));
    }
}

fn vec_map_get<'a, K: PartialEq, V>(map: &'a [(K, V)], key: &K) -> Option<&'a V> {
    map.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

impl Definitions {
    fn style(&mut self, mut id: i64) -> Style {
        let mut path = Vec::new();
        let mut seen = Vec::new();
        let mut result = loop {
            if let Some(style) = vec_map_get(&self.resolved, &id) {
                break *style;
            }
            if seen.contains(&id) {
                break Style::default();
            }
            seen.push(id);
            let Some(style) = vec_map_get(&self.styles, &id) else {
                break Style::default();
            };
            path.push((id, *style));
            match style.base {
                Some(base) => id = base,
                None => break Style::default(),
            }
        };
        for (id, style) in path.into_iter().rev() {
            result.flags = (result.flags & !style.mask) | style.flags;
            result.mask |= style.mask;
            result.outline = style.outline.or(result.outline);
            result.table = style.table.or(result.table);
            result.font = style.font.or(result.font);
            result.uppercase = style.uppercase.or(result.uppercase);
            result.hidden = style.hidden.or(result.hidden);
            result.prefix = style.prefix.or(result.prefix);
            vec_map_set(&mut self.resolved, id, result);
        }
        result
    }

    fn list(&self, id: i64, level: usize) -> Option<Level> {
        if let Some(&(list, start)) = vec_map_get(&self.overrides, &id) {
            let mut properties = *vec_map_get(&self.lists, &list)?.get(level)?;
            if level == 0 {
                properties.start = start.unwrap_or(properties.start);
            }
            Some(properties)
        } else {
            vec_map_get(&self.legacy, &id).copied()
        }
    }
}

struct Parser<'a> {
    context: &'a mut Context,
    budget: Budget,
    definitions: Definitions,
    meta: weavon_ast::Meta,
    media: Vec<(String, MediaItem)>,
    default_font: i64,
}

pub(crate) fn read(sources: &Sources, _: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let size = sources.0.iter().try_fold(0u64, |sum, source| {
        sum.checked_add(source.text.len() as u64)
    });
    if size.is_none_or(|size| size > context.limits.max_input_size) {
        return Err(crate::BoxError::from(crate::app_err(
            "The RTF input size limit was exceeded.",
        )));
    }
    let input = sources.concat();
    let tokens = lexer::tokenize(&input, context.limits.max_nesting_depth)?;
    let mut parser = Parser {
        budget: Budget {
            depth: context.limits.max_nesting_depth,
            cells_left: context.limits.max_table_cells,
        },
        context,
        definitions: Definitions::default(),
        meta: Default::default(),
        media: Vec::new(),
        default_font: 0,
    };
    let (blocks, _) = parser.blocks(&tokens, 0, tokens.len(), State::default(), true)?;
    for (path, item) in parser.media {
        parser.context.media.insert(path, item);
    }
    Ok(Pandoc {
        meta: parser.meta,
        blocks,
    })
}

impl Parser<'_> {
    fn blocks(
        &mut self,
        tokens: &[Token<'_>],
        start: usize,
        end: usize,
        state: State,
        root: bool,
    ) -> Result<(Vec<Block>, usize)> {
        let mut output = Box::<Output>::default();
        self.walk(tokens, start, end, state, &mut output, None, root)?;
        self.paragraph(&mut output, None)?;
        output.flow.finish(&mut self.budget)
    }

    fn paragraph(&mut self, output: &mut Output, link: Option<&str>) -> Result<()> {
        let depth = std::mem::take(&mut output.inline_depth);
        let items = output.inlines(link);
        if items.is_empty() {
            return Ok(());
        }
        let inline_code = std::mem::take(&mut output.inline_code);
        let block = match (output.para.level, &items[..]) {
            (Some(level), _) => {
                let mut items = items;
                if let [Inline::Strong(whole)] = &mut items[..] {
                    items = std::mem::take(whole);
                }
                Block::header(level.saturating_add(1), Attr::default(), items)
            }
            (None, [Inline::Code(b)]) if !inline_code => {
                let (_, code) = &**b;
                Block::code_block(Attr::default(), code.clone())
            }
            _ => Block::Para(items),
        };
        let level = output.para.list_level;
        let marker = std::mem::take(&mut output.marker);
        let list = output.para.list.and_then(|id| {
            self.definitions.list(id, level).map(|props| ListItem {
                id,
                level,
                marker: marker || self.definitions.legacy.iter().any(|(k, _)| *k == id),
                ordered: props.attributes(),
            })
        });
        output
            .flow
            .paragraph(block, output.para.table, list, depth, &mut self.budget)
    }

    fn style(&self, state: State) -> u8 {
        state.style
            | if self.definitions.fonts.contains(&state.font) {
                MONO
            } else {
                0
            }
    }

    fn text(&self, output: &mut Output, state: State, text: &str, link: Option<&str>) {
        if !text.is_empty() {
            output.high_surrogate = None;
        }
        if state.hidden {
            return;
        }
        if state.fallback != 1 && self.style(state) & MONO != 0 {
            output.inline_code = true;
            self.inline(
                output,
                state,
                Inline::code(Attr::default(), weavon_core::shared::text_from(text)),
                link,
            );
        } else if !text.is_empty() {
            output.para = state.para;
            output.runs.set_style(self.style(state), link);
            if state.uppercase {
                output
                    .runs
                    .text
                    .extend(text.chars().flat_map(char::to_uppercase));
            } else {
                output.runs.text.push_str(text);
            }
        }
    }

    fn inline(&self, output: &mut Output, state: State, inline: Inline, link: Option<&str>) {
        output.high_surrogate = None;
        if !state.hidden {
            output.para = state.para;
            output.runs.inline(inline, self.style(state), link);
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the recursive walk passes the token range, the state, the output and the link to each group level"
    )]
    fn walk(
        &mut self,
        tokens: &[Token<'_>],
        start: usize,
        end: usize,
        mut state: State,
        output: &mut Output,
        link: Option<&str>,
        root: bool,
    ) -> Result<()> {
        let mut index = start;
        let mut stack = Vec::new();
        let mut skip = 0;
        while index < end {
            let token = tokens[index];
            index += 1;
            if skip > 0 {
                match token {
                    Token::Text(text) => {
                        let mut rest = text.chars();
                        let count = skip.min(text.len());
                        for _ in 0..count {
                            if rest.as_str().starts_with('\t') {
                                skip = 0;
                                break;
                            }
                            if rest.next().is_none() {
                                break;
                            }
                            skip -= 1;
                        }
                        self.text(output, state, rest.as_str(), link);
                        continue;
                    }
                    Token::Hex(_) => {
                        skip -= 1;
                        self.text(output, state, "", link);
                        continue;
                    }
                    _ => skip = 0,
                }
            }
            match token {
                Token::Open(close) => {
                    let (name, content, starred) = destination(tokens, index, close);
                    if self.group(tokens, name, content, close, state, output, link)? || starred {
                        index = close + 1;
                    } else {
                        stack.push(state);
                    }
                }
                Token::Close => {
                    if let Some(saved) = stack.pop() {
                        if self.style(saved) != self.style(state) {
                            output.runs.flush(link);
                        }
                        state = saved;
                    }
                }
                Token::Text(text) => self.text(output, state, text, link),
                Token::Hex(byte) => {
                    self.text(
                        output,
                        state,
                        state.code_page.decode(byte).encode_utf8(&mut [0; 4]),
                        link,
                    );
                }
                Token::Symbol(symbol) => {
                    let character = match symbol {
                        '\\' | '{' | '}' => symbol,
                        '~' => '\u{a0}',
                        '-' => '\u{ad}',
                        '_' => '\u{2011}',
                        '\n' | '\r' => {
                            self.inline(output, state, Inline::LineBreak, link);
                            continue;
                        }
                        _ => continue,
                    };
                    self.text(output, state, character.encode_utf8(&mut [0; 4]), link);
                }
                Token::Binary(_) => {}
                Token::Word("u", Some(unit)) => {
                    skip = state.fallback;
                    let unit = unit as u16;
                    let high = output.high_surrogate.take();
                    let value = match unit {
                        0xd800..=0xdbff => {
                            output.high_surrogate = Some(unit);
                            None
                        }
                        0xdc00..=0xdfff => high.map(|high| {
                            0x10000 + ((u32::from(high) - 0xd800) << 10) + u32::from(unit) - 0xdc00
                        }),
                        unit => Some(u32::from(unit)),
                    };
                    if let Some(character) = value.and_then(char::from_u32) {
                        self.text(output, state, character.encode_utf8(&mut [0; 4]), link);
                    }
                }
                Token::Word("s", Some(id)) => {
                    self.apply_style(tokens, id, &mut state, output, link)?;
                }
                Token::Word(name, number) => {
                    self.control(
                        name,
                        number,
                        &mut state,
                        output,
                        link,
                        !root || !stack.is_empty(),
                    )?;
                    if name == "pard" {
                        self.apply_style(tokens, 0, &mut state, output, link)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn apply_style(
        &mut self,
        tokens: &[Token<'_>],
        id: i64,
        state: &mut State,
        output: &mut Output,
        link: Option<&str>,
    ) -> Result<()> {
        let style = self.definitions.style(id);
        state.para.level = style.outline;
        if let Some(depth) = style.table {
            self.paragraph(output, link)?;
            state.para.table = self.depth(depth)?;
            output
                .flow
                .leave_completed(state.para.table, &mut self.budget)?;
        }
        state.style = (state.style & !style.mask) | style.flags;
        state.font = style.font.unwrap_or(state.font);
        state.uppercase = style.uppercase.unwrap_or(state.uppercase);
        state.hidden = style.hidden.unwrap_or(state.hidden);
        if let Some((start, end)) = style.prefix {
            self.walk(tokens, start, end, *state, output, link, false)?;
        }
        Ok(())
    }

    fn control(
        &mut self,
        name: &str,
        number: Option<i64>,
        state: &mut State,
        output: &mut Output,
        link: Option<&str>,
        scoped: bool,
    ) -> Result<()> {
        let value = number.unwrap_or(1);
        let flag = format_flag(name);
        if flag != 0 && scoped {
            if format_enabled(name, value) {
                state.style |= flag;
            } else {
                state.style &= !flag;
            }
            return Ok(());
        }
        match name {
            "ansi" => state.code_page = CodePage::Ansi,
            "mac" => state.code_page = CodePage::Mac,
            "pc" => state.code_page = CodePage::Pc,
            "pca" => state.code_page = CodePage::Pca,
            "ansicpg" => {
                if !self.context.compat_mode().is_compat()
                    && let Some(page) = CodePage::windows(value)
                {
                    state.code_page = page;
                } else if value != 1252 {
                    self.context.report(LogMessage::UnsupportedCodePage(value));
                }
            }
            "uc" if number.is_some() => {
                state.fallback = usize::try_from(value).unwrap_or_default();
            }
            "deff" => {
                self.default_font = value;
                state.font = value;
            }
            "f" if scoped => state.font = value,
            "v" => state.hidden = value != 0,
            "caps" => state.uppercase = value != 0,
            "htmlrtf" => state.html_rtf = value != 0,
            "plain" => {
                state.style = 0;
                state.font = self.default_font;
                state.hidden = false;
                state.uppercase = false;
            }
            "outlinelevel" => state.para.level = Some(value),
            "ls" => state.para.list = Some(value),
            "ilvl" => state.para.list_level = self.depth(value)?,
            "intbl" | "itap" => {
                self.paragraph(output, link)?;
                state.para.table = if name == "intbl" {
                    state.para.table.max(1)
                } else {
                    self.depth(value)?
                };
                if name == "itap" {
                    output
                        .flow
                        .leave_completed(state.para.table, &mut self.budget)?;
                }
            }
            "par" | "pard" => {
                self.paragraph(output, link)?;
                if name == "pard" {
                    state.para = Paragraph::default();
                    state.style = 0;
                    state.hidden = false;
                    state.uppercase = false;
                    state.font = self.default_font;
                }
            }
            "line" => self.inline(output, *state, Inline::LineBreak, link),
            "cell" | "nestcell" => {
                self.paragraph(output, link)?;
                let depth = if name == "cell" {
                    1
                } else {
                    state.para.table.max(2)
                };
                if depth > self.budget.depth {
                    return Err(crate::BoxError::from(crate::app_err(
                        "RTF tables are nested too deeply.",
                    )));
                }
                output.flow.cell(depth, &mut self.budget)?;
            }
            "row" | "nestrow" => {
                if state.para.table > 0 {
                    self.paragraph(output, link)?;
                }
                let depth = if name == "row" {
                    1
                } else {
                    state.para.table.max(2)
                };
                if depth > self.budget.depth {
                    return Err(crate::BoxError::from(crate::app_err(
                        "RTF tables are nested too deeply.",
                    )));
                }
                output.flow.row(depth, &mut self.budget)?;
            }
            "tab" => self.text(output, *state, "\t", link),
            "zwnj" if self.context.compat_mode().is_native() => {
                self.text(output, *state, "\u{200c}", link)
            }
            "zwj" if self.context.compat_mode().is_native() => {
                self.text(output, *state, "\u{200d}", link)
            }
            "ltrmark" if self.context.compat_mode().is_native() => {
                self.text(output, *state, "\u{200e}", link)
            }
            "rtlmark" if self.context.compat_mode().is_native() => {
                self.text(output, *state, "\u{200f}", link)
            }
            "emdash" => self.text(output, *state, "—", link),
            "endash" => self.text(output, *state, "–", link),
            "emspace" | "enspace" | "qmspace" => self.text(output, *state, " ", link),
            "lquote" => self.text(output, *state, "‘", link),
            "rquote" => self.text(output, *state, "’", link),
            "ldblquote" => self.text(output, *state, "“", link),
            "rdblquote" => self.text(output, *state, "”", link),
            "bullet" => self.text(output, *state, "•", link),
            _ => {}
        }
        Ok(())
    }

    fn depth(&self, value: i64) -> Result<usize> {
        let depth = usize::try_from(value).unwrap_or_default();
        if depth > self.budget.depth {
            return Err(crate::BoxError::from(crate::app_err(
                "The RTF nesting limit was exceeded.",
            )));
        }
        Ok(depth)
    }
}

fn destination<'a>(tokens: &[Token<'a>], start: usize, end: usize) -> (&'a str, usize, bool) {
    let starred = matches!(tokens.get(start), Some(Token::Symbol('*')));
    let cursor = start + usize::from(starred);
    match tokens.get(cursor).filter(|_| cursor < end) {
        Some(Token::Word(name, _)) => (name, cursor + 1, starred),
        _ => ("", cursor, starred),
    }
}
