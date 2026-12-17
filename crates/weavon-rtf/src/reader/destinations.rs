use crate::CrateResult as Result;
use weavon_archive::media::sha1_hex;
use weavon_ast::{Attr, Inline, MetaValue, Target};
use weavon_core::{Error, MediaItem};

use super::{
    Level, Output, Paragraph, Parser, State, Style, destination, format_enabled, format_flag,
    vec_map_set,
};
use crate::lexer::{CodePage, Token};

impl Parser<'_> {
    #[allow(
        clippy::too_many_arguments,
        reason = "the recursive walk passes the token range, the state, the output and the link to each group level"
    )]
    pub(super) fn group(
        &mut self,
        tokens: &[Token<'_>],
        name: &str,
        start: usize,
        end: usize,
        state: State,
        output: &mut Output,
        link: Option<&str>,
    ) -> Result<bool> {
        match name {
            "fonttbl" => self.fonts(tokens, start, end),
            "stylesheet" => self.stylesheet(tokens, start, end),
            "listtable" => {
                for (_, start, end) in
                    groups(tokens, start, end).filter(|(name, _, _)| *name == "list")
                {
                    if let Some(id) = number(tokens, start, end, "listid") {
                        let levels = groups(tokens, start, end)
                            .filter(|(name, _, _)| *name == "listlevel")
                            .map(|(_, start, end)| Level {
                                kind: number(tokens, start, end, "levelnfc").unwrap_or(0),
                                start: number(tokens, start, end, "levelstartat").unwrap_or(1),
                            })
                            .collect();
                        vec_map_set(&mut self.definitions.lists, id, levels);
                    }
                }
            }
            "listoverridetable" => {
                for (_, start, end) in
                    groups(tokens, start, end).filter(|(name, _, _)| *name == "listoverride")
                {
                    if let (Some(id), Some(list)) = (
                        number(tokens, start, end, "ls"),
                        number(tokens, start, end, "listid"),
                    ) {
                        let first =
                            groups(tokens, start, end).find(|(name, _, _)| *name == "lfolevel");
                        let start = first
                            .and_then(|(_, start, end)| number(tokens, start, end, "levelstartat"));
                        vec_map_set(&mut self.definitions.overrides, id, (list, start));
                    }
                }
            }
            "pn" => {
                if let Some(id) = number(tokens, start, end, "ls") {
                    let mut kind = 0;
                    for token in direct(tokens, start, end) {
                        kind = match token {
                            Token::Word("pnlvlblt", _) => 23,
                            Token::Word("pnucrm", _) => 1,
                            Token::Word("pnlcrm", _) => 2,
                            Token::Word("pnucltr", _) => 3,
                            Token::Word("pnlcltr", _) => 4,
                            _ => kind,
                        };
                    }
                    let start = number(tokens, start, end, "pnstart").unwrap_or(1);
                    vec_map_set(&mut self.definitions.legacy, id, Level { kind, start });
                }
            }
            "listtext" | "pntext" => {
                self.paragraph(output, link)?;
                output.marker = true;
            }
            "info" => self.info(tokens, start, end, state)?,
            "generator" => self.metadata(name, tokens, start, end, state)?,
            "bkmkstart" | "bkmkend" => {
                let id = self.destination_text(tokens, start, end, state)?;
                if name == "bkmkstart" || output.bookmark.as_ref() == Some(&id) {
                    output.bookmark_part(link);
                    output.bookmark = if name == "bkmkstart" { Some(id) } else { None };
                }
            }
            "footnote" => {
                output.high_surrogate = None;
                if state.hidden {
                    return Ok(true);
                }
                let state_in_note = State {
                    para: Paragraph::default(),
                    ..state
                };
                let mut start = start;
                if matches!(tokens.get(start), Some(Token::Word("chftn", _))) {
                    start += 1;
                    if matches!(tokens.get(start), Some(Token::Symbol('~'))) {
                        start += 1;
                    }
                }
                let depth = self.budget.depth;
                self.budget.depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| crate::app_err("RTF notes are nested too deeply."))?;
                let result = self.blocks(tokens, start, end, state_in_note, false);
                self.budget.depth = depth;
                let (blocks, note_depth) = result?;
                // The last run determines the paragraph's list or table.
                // Include the note depth when the paragraph enters that container.
                output.inline_depth = output.inline_depth.max(note_depth + 1);
                output.para = state.para;
                output.runs.inline(Inline::Note(blocks), 0, link);
            }
            "field" => {
                if !state.html_rtf {
                    self.field(tokens, start, end, state, output)?;
                }
            }
            "pict" => {
                if let Some(image) = self.picture(tokens, start, end)? {
                    self.inline(output, state, image, link);
                }
            }
            "shp" | "shpinst" | "shppict" | "nonshppict" => {
                let mut cursor = start;
                while cursor < end {
                    if let Token::Open(close) = tokens[cursor] {
                        let (name, start, _) = destination(tokens, cursor + 1, close);
                        if name == "pict" {
                            if let Some(image) = self.picture(tokens, start, close)? {
                                self.inline(output, state, image, link);
                            }
                            cursor = close;
                        } else if name == "shptxt" {
                            self.walk(tokens, start, close, state, output, link, false)?;
                            cursor = close;
                        } else if name == "shprslt" {
                            cursor = close;
                        }
                    }
                    cursor += 1;
                }
            }
            "nesttableprops" => {
                self.walk(tokens, start, end, state, output, link, false)?;
            }
            "colortbl" | "filetbl" | "revtbl" | "rsidtbl" | "header" | "headerl" | "headerr"
            | "headerf" | "footer" | "footerl" | "footerr" | "footerf" | "nonesttables"
            | "object" | "annotation" | "fldinst" | "datafield" | "xmlnstbl" | "themedata"
            | "colorschememapping" | "mmathpr" | "listpicture" => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn stylesheet(&mut self, tokens: &[Token<'_>], start: usize, end: usize) {
        for (name, start, end) in groups(tokens, start, end) {
            let id = match tokens.get(start.wrapping_sub(1)) {
                Some(Token::Word("s", Some(id))) => *id,
                _ if matches!(name, "cs" | "ts") => 0,
                _ => continue,
            };
            let mut style = Style::default();
            for token in direct(tokens, start, end) {
                if let Token::Word(name, number) = token {
                    let value = number.unwrap_or(1);
                    let flag = format_flag(name);
                    style.mask |= flag;
                    style.flags &= !flag;
                    if format_enabled(name, value) {
                        style.flags |= flag;
                    }
                    match name {
                        "sbasedon" => style.base = number,
                        "outlinelevel" => style.outline = number,
                        "itap" => style.table = number,
                        "caps" => style.uppercase = Some(value != 0),
                        "v" => style.hidden = Some(value != 0),
                        "f" => style.font = number,
                        _ => {}
                    }
                }
            }
            // The last text token contains the style name. Earlier tokens can
            // contain part of the name when it has an escape.
            if let Some(Token::Text(name)) = tokens.get(end.wrapping_sub(1))
                && name.ends_with(';')
            {
                let prefix_end = end - 1;
                let mut prefix = prefix_end;
                while prefix > start
                    && matches!(
                        tokens[prefix - 1],
                        Token::Text(_)
                            | Token::Hex(_)
                            | Token::Word("u" | "uc", _)
                            | Token::Symbol(_)
                    )
                {
                    prefix -= 1;
                }
                if prefix < prefix_end {
                    style.prefix = Some((prefix, prefix_end));
                }
            }
            vec_map_set(&mut self.definitions.styles, id, style);
        }
        self.definitions.resolved.clear();
    }

    fn info(&mut self, tokens: &[Token<'_>], start: usize, end: usize, state: State) -> Result<()> {
        for (name, start, end) in groups(tokens, start, end) {
            match name {
                "title" | "author" | "subject" | "keywords" | "operator" | "company"
                | "manager" | "category" | "comment" | "doccomm" | "hlinkbase" | "generator" => {
                    self.metadata(name, tokens, start, end, state)?;
                }
                "upr" => {
                    if let Some((_, start, end)) =
                        groups(tokens, start, end).find(|(name, _, _)| *name == "ud")
                    {
                        let mut state = state;
                        if let Some(fallback) = number(tokens, start, end, "uc") {
                            state.fallback = usize::try_from(fallback).unwrap_or_default();
                        }
                        self.info(tokens, start, end, state)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn fonts(&mut self, tokens: &[Token<'_>], start: usize, end: usize) {
        let native = self.context.compat_mode().is_native();
        for (name, start, end) in
            groups(tokens, start, end).chain(std::iter::once(("", start, end)))
        {
            let mut id = match (name, tokens.get(start.wrapping_sub(1))) {
                ("f", Some(Token::Word("f", id))) => *id,
                _ => None,
            };
            let mut charset = None;
            let mut code_page = None;
            for token in direct(tokens, start, end).chain([Token::Word("f", None)]) {
                match token {
                    Token::Word("f", font) => {
                        if native
                            && let Some(id) = id
                            && let Some(page) = code_page
                                .or_else(|| charset.and_then(windows_charset_page))
                                .and_then(CodePage::windows)
                        {
                            self.definitions.font_pages.insert(id, page);
                        }
                        id = font;
                        charset = None;
                        code_page = None;
                    }
                    Token::Word("fcharset", value) => charset = value,
                    Token::Word("cpg", value) => code_page = value,
                    Token::Word("fmodern", _) => {
                        if let Some(id) = id
                            && !self.definitions.fonts.contains(&id)
                        {
                            self.definitions.fonts.push(id);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn metadata(
        &mut self,
        name: &str,
        tokens: &[Token<'_>],
        start: usize,
        end: usize,
        state: State,
    ) -> Result<()> {
        let mut output = Box::<Output>::default();
        self.walk(tokens, start, end, state, &mut output, None, false)?;
        self.meta
            .insert(name, MetaValue::MetaInlines(output.inlines(None)));
        Ok(())
    }

    fn destination_text(
        &mut self,
        tokens: &[Token<'_>],
        start: usize,
        end: usize,
        state: State,
    ) -> Result<String> {
        let mut output = Box::<Output>::default();
        self.walk(tokens, start, end, state, &mut output, None, false)?;
        Ok((weavon_core::shared::stringify(&output.inlines(None))).into_string())
    }

    fn field(
        &mut self,
        tokens: &[Token<'_>],
        start: usize,
        end: usize,
        state: State,
        output: &mut Output,
    ) -> Result<()> {
        let Some(Token::Open(instruction_end)) =
            tokens.get(start..end).unwrap_or_default().first().copied()
        else {
            return Ok(());
        };
        let ("fldinst", instruction, true) = destination(tokens, start + 1, instruction_end) else {
            return Ok(());
        };
        let (instruction_tokens, grouped) = match tokens.get(instruction) {
            Some(Token::Open(close)) if instruction < instruction_end => (
                tokens.get(instruction + 1..*close).unwrap_or_default(),
                true,
            ),
            _ => (
                tokens.get(instruction..instruction_end).unwrap_or_default(),
                false,
            ),
        };
        let url = hyperlink(instruction_tokens, grouped);
        let url = url.as_deref();
        if let Some((_, first, close)) =
            groups(tokens, instruction_end + 1, end).find(|(name, _, _)| *name == "fldrslt")
        {
            if url.is_some() {
                output.runs.flush(None);
            }
            self.walk(tokens, first, close, state, output, url, false)?;
            if url.is_some() {
                output.runs.set_style(self.style(state), url);
                output.runs.flush(url);
            }
        }
        Ok(())
    }

    fn picture(
        &mut self,
        tokens: &[Token<'_>],
        start: usize,
        end: usize,
    ) -> Result<Option<Inline>> {
        let limit = self.context.limits.max_resource_size;
        let mut format = None;
        let mut width = None;
        let mut height = None;
        let mut binary = false;
        let mut hex = start..start;
        let mut index = start;
        while index < end {
            match tokens[index] {
                Token::Open(close) => index = close,
                Token::Word("pngblip", _) => format = Some(("png", "image/png")),
                Token::Word("jpegblip", _) => format = Some(("jpg", "image/jpeg")),
                Token::Word("emfblip", _) => format = Some(("emf", "image/emf")),
                Token::Word("picwgoal", Some(value)) => width = Some(value),
                Token::Word("pichgoal", Some(value)) => height = Some(value),
                Token::Binary(text) => binary |= !text.is_empty(),
                Token::Text(_) => {
                    if hex.end != index {
                        hex.start = index;
                    }
                    hex.end = index + 1;
                }
                _ => {}
            }
            index += 1;
        }
        let Some((ext, mime)) = format else {
            return Ok(None);
        };
        let mut media = Vec::new();
        if binary {
            for token in direct(tokens, start, end) {
                if let Token::Binary(text) = token {
                    for character in text.chars() {
                        picture_byte(&mut media, limit, character as u8)?;
                    }
                }
            }
        } else {
            let mut digit = None;
            for token in &tokens[hex] {
                if let Token::Text(text) = token {
                    for character in text.chars() {
                        if let Some(first) = digit.take() {
                            picture_byte(&mut media, limit, picture_pair(first, Some(character)))?;
                        } else {
                            digit = Some(character);
                        }
                    }
                }
            }
            if let Some(first) = digit {
                picture_byte(&mut media, limit, picture_pair(first, None))?;
            }
        }
        let mut attr = Attr::default();
        for (key, value) in [("width", width), ("height", height)] {
            if let Some(value) = value {
                let inches = value as f64 / 1440.0;
                attr.attributes.push((
                    weavon_core::shared::text_from(key),
                    format!("{inches:?}in").into(),
                ));
            }
        }
        let path = weavon_data::concat3(&sha1_hex(&media), ".", ext);
        vec_map_set(
            &mut self.media,
            path.clone(),
            MediaItem {
                mime_type: weavon_core::shared::text_from(mime),
                contents: media,
            },
        );
        Ok(Some(Inline::image(
            attr,
            vec![Inline::Str(weavon_core::shared::text_from("image"))],
            Target::new(path, ""),
        )))
    }
}

fn hyperlink(tokens: &[Token<'_>], grouped: bool) -> Option<String> {
    let mut tokens = tokens.iter();
    let text = tokens.find_map(|token| match token {
        Token::Text(text) => Some(*text),
        _ => None,
    })?;
    let rest = text.trim_start().strip_prefix("HYPERLINK")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    if rest.is_empty()
        && grouped
        && let (Some(Token::Symbol('\\')), Some(Token::Text(local))) =
            (tokens.next(), tokens.next())
        && let Some(mark) = local
            .strip_prefix('l')
            .filter(|mark| mark.starts_with(char::is_whitespace))
    {
        return Some(weavon_data::concat2("#", field_target(mark.trim_start())));
    }
    Some(field_target(rest).to_owned())
}

fn field_target(text: &str) -> &str {
    if let Some(quoted) = text.strip_prefix('"') {
        quoted.split('"').next().unwrap_or_default()
    } else {
        text.split_whitespace().next().unwrap_or_default()
    }
}

fn picture_byte(bytes: &mut Vec<u8>, limit: u64, byte: u8) -> Result<()> {
    if bytes.len() as u64 >= limit {
        return Err(crate::BoxError::from(Error::App(
            weavon_core::shared::text_from("The RTF picture size limit was exceeded."),
        )));
    }
    bytes.push(byte);
    Ok(())
}

fn picture_pair(first: char, second: Option<char>) -> u8 {
    match (
        first.to_digit(16),
        second.map(|character| character.to_digit(16)),
    ) {
        (Some(high), Some(Some(low))) => (16 * high + low) as u8,
        (Some(value), None) => value as u8,
        _ => 0,
    }
}

fn groups<'a, 't>(
    tokens: &'t [Token<'a>],
    mut start: usize,
    end: usize,
) -> impl Iterator<Item = (&'a str, usize, usize)> + use<'a, 't> {
    std::iter::from_fn(move || {
        while start < end {
            if let Token::Open(close) = tokens[start] {
                let (name, first, _) = destination(tokens, start + 1, close);
                start = close + 1;
                return Some((name, first, close));
            }
            start += 1;
        }
        None
    })
}

fn direct<'a, 't>(
    tokens: &'t [Token<'a>],
    mut start: usize,
    end: usize,
) -> impl Iterator<Item = Token<'a>> + use<'a, 't> {
    std::iter::from_fn(move || {
        while start < end {
            let token = tokens[start];
            start += 1;
            if let Token::Open(close) = token {
                start = close + 1;
            } else {
                return Some(token);
            }
        }
        None
    })
}

fn windows_charset_page(charset: i64) -> Option<i64> {
    Some(match charset {
        238 => 1250,
        204 => 1251,
        161 => 1253,
        162 => 1254,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        163 => 1258,
        _ => return None,
    })
}

fn number(tokens: &[Token<'_>], start: usize, end: usize, name: &str) -> Option<i64> {
    direct(tokens, start, end).find_map(|token| match token {
        Token::Word(word, value) if word == name => value,
        _ => None,
    })
}
