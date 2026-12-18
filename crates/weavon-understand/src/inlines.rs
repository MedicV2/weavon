use std::collections::BTreeSet;

use weavon_ast::{Attr, Inline};

use crate::runs::{FontStyle, TextRun};
use crate::segments::{TextLine, is_unspaced_script, needs_space};

const SCRIPT_SIZE_RATIO: f32 = 0.85;
const SUPERSCRIPT_RISE: f32 = 0.15;
const SUBSCRIPT_DROP: f32 = 0.1;
const SOFT_HYPHEN: char = '\u{ad}';
const HYPHENS: [char; 2] = ['-', '\u{2010}'];
const LIGATURES: &[(char, &str)] = &[
    ('\u{fb00}', "ff"),
    ('\u{fb01}', "fi"),
    ('\u{fb02}', "fl"),
    ('\u{fb03}', "ffi"),
    ('\u{fb04}', "ffl"),
    ('\u{fb05}', "st"),
    ('\u{fb06}', "st"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Script {
    Normal,
    Super,
    Sub,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Style {
    font: FontStyle,
    script: Script,
}

enum Token {
    Text(String, Style),
    Space,
}

pub(crate) struct Lexicon {
    compounds: BTreeSet<String>,
}

impl Lexicon {
    pub(crate) fn new(runs: &[TextRun<'_>]) -> Self {
        let compounds = runs
            .iter()
            .flat_map(|run| run.text.split_whitespace())
            .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|word| word.contains('-') && word.split('-').all(|part| !part.is_empty()))
            .map(str::to_lowercase)
            .collect();
        Self { compounds }
    }
}

#[derive(Default)]
struct Tokens(Vec<Token>);

impl Tokens {
    fn space(&mut self) {
        if matches!(self.0.last(), Some(Token::Text(..))) {
            self.0.push(Token::Space);
        }
    }

    fn word(&mut self, word: String, style: Style) {
        match self.0.last_mut() {
            Some(Token::Text(last, last_style)) if *last_style == style => last.push_str(&word),
            _ => self.0.push(Token::Text(word, style)),
        }
    }

    fn text(&mut self, text: &str, style: Style) {
        let mut word = String::new();
        for c in text.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                if !word.is_empty() {
                    self.word(std::mem::take(&mut word), style);
                }
                self.space();
            } else if let Some((_, expansion)) =
                LIGATURES.iter().find(|(ligature, _)| *ligature == c)
            {
                word.push_str(expansion);
            } else {
                word.push(c);
            }
        }
        if !word.is_empty() {
            self.word(word, style);
        }
    }

    fn line_break(&mut self, next: &str, lexicon: &Lexicon) {
        let Some(Token::Text(last, _)) = self.0.last_mut() else {
            return;
        };
        let mut ending = last.chars().rev();
        let (Some(end), before) = (ending.next(), ending.next()) else {
            return;
        };
        let next_char = next.chars().next();
        let letters =
            before.is_some_and(char::is_alphabetic) && next_char.is_some_and(char::is_alphabetic);
        let digits = before.is_some_and(|c| c.is_ascii_digit())
            && next_char.is_some_and(|c| c.is_ascii_digit());
        let drop_end = match end {
            SOFT_HYPHEN => true,
            _ if HYPHENS.contains(&end) && letters => {
                let left = &last[..last.len() - end.len_utf8()];
                let left_word = left
                    .rsplit(|c: char| !(c.is_alphanumeric() || c == '-'))
                    .next()
                    .unwrap_or(left);
                let right_word: String = next.chars().take_while(|c| c.is_alphanumeric()).collect();
                let compound = weavon_ast::join_text!(left_word, "-", right_word).to_lowercase();
                let keep = next_char.is_some_and(char::is_uppercase)
                    || left_word.contains('-')
                    || lexicon.compounds.contains(&compound);
                !keep
            }
            _ if HYPHENS.contains(&end) && digits => false,
            '\u{2013}' | '\u{2014}' | '/' => false,
            _ if is_unspaced_script(end) && next_char.is_some_and(is_unspaced_script) => false,
            _ => {
                self.0.push(Token::Space);
                return;
            }
        };
        if drop_end {
            last.pop();
            if last.is_empty() {
                self.0.pop();
            }
        }
    }
}

fn script(run: &TextRun<'_>, size: f32, baseline: f32) -> Script {
    if run.size > SCRIPT_SIZE_RATIO * size {
        return Script::Normal;
    }
    let rise = baseline - run.baseline;
    if rise > SUPERSCRIPT_RISE * size {
        Script::Super
    } else if -rise > SUBSCRIPT_DROP * size {
        Script::Sub
    } else {
        Script::Normal
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bold {
    Keep,
    Drop,
}

pub(crate) fn paragraph_inlines(
    lines: &[TextLine<'_>],
    lexicon: &Lexicon,
    bold: Bold,
) -> Vec<Inline> {
    let mut tokens = Tokens::default();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            let next = line.runs.first().map_or("", |run| run.text.trim_start());
            tokens.line_break(next, lexicon);
        }
        let baseline = line.baseline();
        for (position, run) in line.runs.iter().enumerate() {
            if position > 0 && needs_space(&line.runs[position - 1], run) {
                tokens.space();
            }
            let font = FontStyle {
                bold: run.style.bold && bold == Bold::Keep,
                ..run.style
            };
            let style = Style {
                font,
                script: script(run, line.size, baseline),
            };
            tokens.text(run.text, style);
        }
    }
    fold(tokens.0)
}

struct Chunk {
    style: Style,
    inlines: Vec<Inline>,
    raw: String,
}

impl Chunk {
    fn wrap(self) -> Vec<Inline> {
        let font = self.style.font;
        let inlines = if font.mono {
            vec![Inline::code(Attr::default(), self.raw.into())]
        } else {
            let mut inlines = self.inlines;
            if font.italic {
                inlines = vec![Inline::Emph(inlines)];
            }
            if font.bold {
                inlines = vec![Inline::Strong(inlines)];
            }
            inlines
        };
        match self.style.script {
            Script::Normal => inlines,
            Script::Super => vec![Inline::Superscript(inlines)],
            Script::Sub => vec![Inline::Subscript(inlines)],
        }
    }
}

fn fold(tokens: Vec<Token>) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut chunk: Option<Chunk> = None;
    let mut space = false;
    for token in tokens {
        let (text, style) = match token {
            Token::Space => {
                space = true;
                continue;
            }
            Token::Text(text, style) => (text, style),
        };
        if let Some(open) = chunk.as_mut().filter(|open| open.style == style) {
            if space {
                open.inlines.push(Inline::Space);
                open.raw.push(' ');
            }
            open.raw.push_str(&text);
            open.inlines.push(Inline::Str(text.into()));
        } else {
            out.extend(chunk.take().map(Chunk::wrap).unwrap_or_default());
            if space && !out.is_empty() {
                out.push(Inline::Space);
            }
            chunk = Some(Chunk {
                style,
                raw: text.clone(),
                inlines: vec![Inline::Str(text.into())],
            });
        }
        space = false;
    }
    out.extend(chunk.map(Chunk::wrap).unwrap_or_default());
    out
}
