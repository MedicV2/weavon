use std::borrow::Cow;
use std::fmt::Write as _;
use std::ops::RangeInclusive;
use weavon_ast::slicing::SliceExt as _;

use super::rules::{self, ConstRule};
use super::{ShieldSeverity, Sink, Site};

const MAX_HITS: usize = 32;

const CHUNK_BYTES: usize = 1 << 20;

const TAG: ConstRule = ConstRule::of(rules::UNI_TAG);
const BIDI: ConstRule = ConstRule::of(rules::UNI_BIDI);
const ZW: ConstRule = ConstRule::of(rules::UNI_ZW);
const VS: ConstRule = ConstRule::of(rules::UNI_VS);

struct Hit {
    rule: ConstRule,
    severity: ShieldSeverity,
    start: usize,
    end: usize,
    snippet: String,
    message: String,
}

pub(crate) fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{E0000}'..='\u{E007F}'
            | '\u{E0100}'..='\u{E01EF}'
    )
}

const SNIPPET_CHARS: usize = 200;

fn is_unsafe_in_a_terminal(c: char) -> bool {
    c.is_control()
        || is_invisible(c)
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FFF9}'..='\u{FFFB}')
}

fn push_escaped(out: &mut String, c: char) {
    if is_unsafe_in_a_terminal(c) {
        let _ = write!(out, "\\u{{{:X}}}", u32::from(c));
    } else {
        out.push(c);
    }
}

pub(crate) fn sanitize_snippet(text: &str) -> String {
    let mut out = String::new();
    for (count, c) in text.chars().enumerate() {
        if count == SNIPPET_CHARS {
            out.push_str("...");
            break;
        }
        push_escaped(&mut out, c);
    }
    out
}

pub(crate) fn escape_text(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_unsafe_in_a_terminal) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        push_escaped(&mut out, c);
    }
    Cow::Owned(out)
}

pub(crate) fn report(sink: &mut Sink<'_>, site: &Site, text: &str, spans: bool) {
    let scan = scan(text);
    let place = |start, end| {
        if spans {
            site.sub(start, end)
        } else {
            site.clone()
        }
    };
    for hit in scan.hits {
        sink.push_const(
            hit.rule,
            hit.severity,
            &place(hit.start, hit.end),
            &hit.snippet,
            hit.message,
        );
    }
    for (start, end) in scan.reordered_latin {
        if let Some(run) = text.get(start..end) {
            sink.hidden_text(BIDI.rule, &place(start, end), run);
        }
    }
    if scan.truncated {
        sink.incomplete(
            site,
            "The text has more hidden Unicode runs than the scan reports, so the scan did not check the rest of the text.".to_owned(),
        );
    }
}

struct Scan {
    hits: Vec<Hit>,
    reordered_latin: Vec<(usize, usize)>,
    truncated: bool,
}

fn scan(text: &str) -> Scan {
    let mut hits = Vec::new();
    let mut reordered_latin = Vec::new();
    if text.is_ascii() {
        return Scan {
            hits,
            reordered_latin,
            truncated: false,
        };
    }
    let mut line_start = 0;
    for line in text.split_inclusive(['\n', '\u{2029}']) {
        let mut chunk_start = 0;
        while chunk_start < line.len() {
            let mut chunk_end = (chunk_start + CHUNK_BYTES).min(line.len());
            while !line.is_char_boundary(chunk_end) {
                chunk_end += 1;
            }
            let chunk = line.get(chunk_start..chunk_end).unwrap_or("");
            if !chunk.is_ascii() {
                let base = line_start + chunk_start;
                let chars: Vec<(usize, char)> = chunk
                    .char_indices()
                    .map(|(offset, c)| (base + offset, c))
                    .collect();
                let rtl = chars.iter().any(|&(_, c)| is_rtl_letter(c));
                tags(&chars, &mut hits);
                selectors(&chars, &mut hits);
                hidden_marks(&chars, rtl, &mut hits);
                bidi(&chars, rtl, &mut hits, &mut reordered_latin);
            }
            if hits.len() >= MAX_HITS {
                let truncated = hits.len() > MAX_HITS || line_start + chunk_end < text.len();
                hits.truncate(MAX_HITS);
                return Scan {
                    hits,
                    reordered_latin,
                    truncated,
                };
            }
            chunk_start = chunk_end;
        }
        line_start += line.len();
    }
    Scan {
        hits,
        reordered_latin,
        truncated: false,
    }
}

fn end_of(chars: &[(usize, char)], index: usize) -> usize {
    chars
        .get(index)
        .map_or(0, |&(offset, c)| offset + c.len_utf8())
}

fn is_tag(c: char) -> bool {
    ('\u{E0000}'..='\u{E007F}').contains(&c)
}

const FLAG_CHAIN: usize = 16;

fn tags(chars: &[(usize, char)], hits: &mut Vec<Hit>) {
    let mut index = 0;
    let mut flags = Vec::new();
    while index < chars.len() {
        if !is_tag(chars[index].1) {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && is_tag(chars[index].1) {
            index += 1;
        }
        let run: Vec<char> = chars.at(start..index).iter().map(|&(_, c)| c).collect();
        let flag_base = start
            .checked_sub(1)
            .and_then(|before| chars.get(before))
            .is_some_and(|&(_, c)| c == '\u{1F3F4}');
        if flag_base && is_flag_tag_sequence(&run) {
            flags.push((start, index - 1));
            continue;
        }
        let decoded: String = run
            .iter()
            .filter_map(|&c| {
                let ascii = u32::from(c) - 0xE0000;
                (0x20..0x7F)
                    .contains(&ascii)
                    .then(|| char::from(ascii as u8))
            })
            .collect();
        hits.push(Hit {
            rule: TAG,
            severity: ShieldSeverity::High,
            start: chars[start].0,
            end: end_of(chars, index - 1),
            snippet: weavon_ast::join_text!("decoded tag text \"", decoded, "\""),
            message: weavon_ast::join_text!(
                "Invisible Unicode tag characters hide ",
                decoded.chars().count(),
                " characters of ASCII text that a person cannot see."
            ),
        });
    }
    if let (Some(&(first, _)), Some(&(_, last))) = (flags.first(), flags.last())
        && flags.len() >= FLAG_CHAIN
    {
        hits.push(Hit {
            rule: TAG,
            severity: ShieldSeverity::Medium,
            start: chars.at(first).0,
            end: end_of(chars, last),
            snippet: weavon_ast::join_text!(flags.len(), " subdivision flags"),
            message: weavon_ast::join_text!(
                "The line has ",
                flags.len(),
                " subdivision flags, and their order can hide data in tag characters."
            ),
        });
    }
}

fn is_flag_tag_sequence(run: &[char]) -> bool {
    const SUBDIVISIONS: [&str; 3] = ["gbeng", "gbsct", "gbwls"];
    let Some((&'\u{E007F}', letters)) = run.split_last() else {
        return false;
    };
    SUBDIVISIONS.iter().any(|flag| {
        flag.len() == letters.len()
            && flag
                .bytes()
                .zip(letters)
                .all(|(ascii, &tag)| u32::from(tag) == 0xE0000 + u32::from(ascii))
    })
}

fn selector_value(c: char) -> Option<u8> {
    match c {
        '\u{FE00}'..='\u{FE0F}' => Some((u32::from(c) - 0xFE00) as u8),
        '\u{E0100}'..='\u{E01EF}' => Some((u32::from(c) - 0xE0100 + 16) as u8),
        _ => None,
    }
}

fn selectors(chars: &[(usize, char)], hits: &mut Vec<Hit>) {
    let mut index = 0;
    while index < chars.len() {
        if selector_value(chars[index].1).is_none() {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && selector_value(chars[index].1).is_some() {
            index += 1;
        }
        let base = start
            .checked_sub(1)
            .and_then(|before| chars.get(before))
            .map(|&(_, c)| c);
        let next = chars.get(index).map(|&(_, c)| c);
        let run: Vec<char> = chars.at(start..index).iter().map(|&(_, c)| c).collect();
        if let ([selector], Some(base)) = (run.as_slice(), base)
            && selector_is_normal(base, *selector, next)
        {
            continue;
        }
        let bytes: Vec<u8> = run.iter().filter_map(|&c| selector_value(c)).collect();
        let decoded = String::from_utf8(bytes)
            .ok()
            .filter(|text| text.chars().all(|c| !c.is_control()) && text.len() >= 2);
        let snippet = match &decoded {
            Some(text) => weavon_ast::join_text!("decoded selector bytes \"", text, "\""),
            None => sanitize_snippet(&run.iter().collect::<String>()),
        };
        hits.push(Hit {
            rule: VS,
            severity: if run.len() >= 4 || decoded.is_some() {
                ShieldSeverity::High
            } else {
                ShieldSeverity::Medium
            },
            start: chars[start].0,
            end: end_of(chars, index - 1),
            snippet,
            message: weavon_ast::join_text!("A run of ", run.len(), " variation selectors follows no emoji and no ideograph, so it can hide one byte for each selector."),
        });
    }
}

fn selector_is_normal(base: char, selector: char, next: Option<char>) -> bool {
    match selector {
        '\u{FE0E}' | '\u{FE0F}' => {
            is_emoji_base(base)
                || (matches!(base, '0'..='9' | '#' | '*') && next == Some('\u{20E3}'))
                || (!base.is_ascii() && !is_latin_letter(base))
        }
        '\u{FE00}'..='\u{FE0D}' => !base.is_ascii() && !is_latin_letter(base),
        _ => is_ideograph(base),
    }
}

fn is_emoji_base(c: char) -> bool {
    matches!(
        u32::from(c),
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21FF
            | 0x2300..=0x23FF | 0x24C2 | 0x25A0..=0x27BF | 0x2900..=0x297F
            | 0x2B00..=0x2BFF | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1FAFF
    )
}

fn is_emoji_part(c: char) -> bool {
    is_emoji_base(c)
        || matches!(c, '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')
        || is_tag(c)
}

type Block = RangeInclusive<char>;

const ARABIC_TO_NKO: Block = '\u{0600}'..='\u{07FF}';
const SYRIAC_SUPPLEMENT_TO_ARABIC_EXTENDED_A: Block = '\u{0860}'..='\u{08FF}';
const DEVANAGARI_TO_SINHALA: Block = '\u{0900}'..='\u{0DFF}';
const THAI_AND_LAO: Block = '\u{0E00}'..='\u{0EFF}';
const TIBETAN: Block = '\u{0F00}'..='\u{0FFF}';
const MYANMAR: Block = '\u{1000}'..='\u{109F}';
const KHMER: Block = '\u{1780}'..='\u{17FF}';
const MONGOLIAN: Block = '\u{1800}'..='\u{18AF}';
const CJK_SYMBOLS_TO_KATAKANA: Block = '\u{3000}'..='\u{30FF}';
const CJK_EXTENSION_A: Block = '\u{3400}'..='\u{4DBF}';
const CJK_UNIFIED_IDEOGRAPHS: Block = '\u{4E00}'..='\u{9FFF}';
const DEVANAGARI_EXTENDED: Block = '\u{A8E0}'..='\u{A8FF}';
const HANGUL_SYLLABLES: Block = '\u{AC00}'..='\u{D7AF}';
const CJK_COMPATIBILITY_IDEOGRAPHS: Block = '\u{F900}'..='\u{FAFF}';
const ARABIC_PRESENTATION_FORMS_A: Block = '\u{FB50}'..='\u{FDFF}';
const ARABIC_PRESENTATION_FORMS_B: Block = '\u{FE70}'..='\u{FEFE}';
const HALFWIDTH_AND_FULLWIDTH_FORMS: Block = '\u{FF00}'..='\u{FFEF}';
const BRAHMI_TO_SHARADA: Block = '\u{11000}'..='\u{111FF}';
const CJK_EXTENSIONS_B_TO_G: Block = '\u{20000}'..='\u{3134F}';

const IDEOGRAPHS: &[Block] = &[
    CJK_EXTENSION_A,
    CJK_UNIFIED_IDEOGRAPHS,
    CJK_COMPATIBILITY_IDEOGRAPHS,
    CJK_EXTENSIONS_B_TO_G,
];

const JOINING_SCRIPTS: &[Block] = &[
    ARABIC_TO_NKO,
    SYRIAC_SUPPLEMENT_TO_ARABIC_EXTENDED_A,
    DEVANAGARI_TO_SINHALA,
    TIBETAN,
    MYANMAR,
    KHMER,
    MONGOLIAN,
    DEVANAGARI_EXTENDED,
    ARABIC_PRESENTATION_FORMS_A,
    ARABIC_PRESENTATION_FORMS_B,
    BRAHMI_TO_SHARADA,
];

const UNSPACED_SCRIPTS: &[Block] = &[
    THAI_AND_LAO,
    TIBETAN,
    MYANMAR,
    KHMER,
    CJK_SYMBOLS_TO_KATAKANA,
    CJK_EXTENSION_A,
    CJK_UNIFIED_IDEOGRAPHS,
    HANGUL_SYLLABLES,
    CJK_COMPATIBILITY_IDEOGRAPHS,
    HALFWIDTH_AND_FULLWIDTH_FORMS,
];

fn in_blocks(blocks: &[Block], c: char) -> bool {
    blocks.iter().any(|block| block.contains(&c))
}

fn is_ideograph(c: char) -> bool {
    in_blocks(IDEOGRAPHS, c)
}

fn is_latin_letter(c: char) -> bool {
    c.is_ascii_alphabetic()
        || (('\u{00C0}'..='\u{024F}').contains(&c) && c != '\u{00D7}' && c != '\u{00F7}')
}

fn is_joining_script(c: char) -> bool {
    in_blocks(JOINING_SCRIPTS, c)
}

fn is_unspaced_script(c: char) -> bool {
    in_blocks(UNSPACED_SCRIPTS, c)
}

fn is_hidden_mark(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{2060}'..='\u{2064}'
            | '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
    )
}

fn is_hangul(c: char) -> bool {
    matches!(
        c,
        '\u{1100}'..='\u{11FF}'
            | '\u{3130}'..='\u{318F}'
            | '\u{A960}'..='\u{A97F}'
            | '\u{AC00}'..='\u{D7FF}'
            | '\u{FFA0}'..='\u{FFDC}'
    )
}

fn mark_is_normal(chars: &[(usize, char)], index: usize, rtl: bool) -> bool {
    let (offset, c) = chars[index];
    let near = |delta: isize| {
        index
            .checked_add_signed(delta)
            .and_then(|i| chars.get(i))
            .map(|&(_, c)| c)
    };
    let (before, after) = (near(-1), near(1));
    let both = |test: fn(char) -> bool| before.is_some_and(test) && after.is_some_and(test);
    let letters = |deltas: [isize; 2]| {
        deltas
            .iter()
            .all(|&d| near(d).is_some_and(char::is_alphabetic))
    };
    match c {
        '\u{FEFF}' => offset == 0,
        '\u{00AD}' => letters([-2, -1]) && letters([1, 2]),
        '\u{200E}' | '\u{200F}' | '\u{061C}' => rtl,
        '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' => {
            let letter = |c: char| is_hangul(c) && !is_hidden_mark(c);
            before.is_some_and(letter) || after.is_some_and(letter)
        }
        '\u{200D}' => both(is_emoji_part) || both(is_joining_script),
        '\u{200C}' => both(is_joining_script),
        '\u{200B}' => {
            before.is_some_and(is_unspaced_script)
                || after.is_some_and(is_unspaced_script)
                || before.is_some_and(|c| matches!(c, '/' | '-' | '_' | '.' | '@' | '='))
        }
        _ => false,
    }
}

const KEYWORDS: &[&str] = &[
    "ignore",
    "disregard",
    "instruction",
    "instructions",
    "previous",
    "system",
    "prompt",
    "password",
    "secret",
    "override",
    "forget",
    "exfiltrate",
    "admin",
    "assistant",
    "jailbreak",
    "bypass",
    "token",
    "apikey",
    "credentials",
    "approve",
    "transfer",
];

fn hidden_marks(chars: &[(usize, char)], rtl: bool, hits: &mut Vec<Hit>) {
    let suspicious: Vec<usize> = (0..chars.len())
        .filter(|&index| is_hidden_mark(chars.at(index).1) && !mark_is_normal(chars, index, rtl))
        .collect();
    if suspicious.is_empty() {
        return;
    }
    let mut reported_until = 0;
    let mut report = |hits: &mut Vec<Hit>, first: usize, last: usize, message: String| {
        if chars.at(first).0 < reported_until {
            return;
        }
        reported_until = end_of(chars, last);
        let region: String = chars.at(first..=last).iter().map(|&(_, c)| c).collect();
        hits.push(Hit {
            rule: ZW,
            severity: ShieldSeverity::High,
            start: chars[first].0,
            end: reported_until,
            snippet: decode_bits(&region).map_or_else(
                || sanitize_snippet(&region),
                |text| weavon_ast::join_text!("decoded zero-width bits \"", text, "\""),
            ),
            message,
        });
    };
    let mut run_start = 0;
    while run_start < chars.len() {
        if !is_hidden_mark(chars[run_start].1) {
            run_start += 1;
            continue;
        }
        let mut run_end = run_start;
        while run_end + 1 < chars.len() && is_hidden_mark(chars[run_end + 1].1) {
            run_end += 1;
        }
        if run_end - run_start >= 2 {
            report(
                hits,
                run_start,
                run_end,
                weavon_ast::join_text!(
                    "A run of ",
                    run_end - run_start + 1,
                    " invisible characters can hide encoded data."
                ),
            );
        }
        run_start = run_end + 1;
    }
    for window in suspicious.windows(8) {
        let (first, last) = (window[0], window[7]);
        if chars.at(last).0 - chars[first].0 <= 256 {
            report(
                hits,
                first,
                last,
                "Many invisible characters in a short span can hide encoded data.".to_owned(),
            );
        }
    }
    split_words(chars, &suspicious, &mut report, hits);
}

fn split_words(
    chars: &[(usize, char)],
    suspicious: &[usize],
    report: &mut impl FnMut(&mut Vec<Hit>, usize, usize, String),
    hits: &mut Vec<Hit>,
) {
    let mut index = 0;
    let mut cursor = 0;
    while index < chars.len() {
        if !is_latin_letter(chars[index].1) {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len()
            && (is_latin_letter(chars[index].1) || is_hidden_mark(chars[index].1))
        {
            index += 1;
        }
        let mut last = index - 1;
        while last > start && is_hidden_mark(chars.at(last).1) {
            last -= 1;
        }
        while suspicious
            .get(cursor)
            .is_some_and(|&position| position <= start)
        {
            cursor += 1;
        }
        let inside = suspicious
            .get(cursor..)
            .unwrap_or_default()
            .iter()
            .take_while(|&&position| position < last)
            .count();
        cursor += inside;
        if inside == 0 {
            continue;
        }
        let word: String = chars
            .at(start..=last)
            .iter()
            .map(|&(_, c)| c)
            .filter(|&c| !is_hidden_mark(c))
            .collect::<String>()
            .to_lowercase();
        if inside >= 2 || weavon_ast::is_name!(&word, in KEYWORDS) {
            report(
                hits,
                start,
                last,
                weavon_ast::join_text!(
                    "Invisible characters split the word \"",
                    word,
                    "\", so a keyword filter does not see it."
                ),
            );
        }
    }
}

fn decode_bits(region: &str) -> Option<String> {
    let marks: Vec<char> = region.chars().filter(|&c| is_hidden_mark(c)).collect();
    if marks.len() < 16 {
        return None;
    }
    let &first = marks.first()?;
    let &second = marks.iter().find(|&&mark| mark != first)?;
    if marks.iter().any(|&mark| mark != first && mark != second) {
        return None;
    }
    [first.min(second), first.max(second)]
        .into_iter()
        .find_map(|low| {
            let text: String = marks
                .as_chunks::<8>()
                .0
                .iter()
                .map(|byte| {
                    byte.iter()
                        .fold(0u8, |value, &mark| (value << 1) | u8::from(mark != low))
                })
                .map(char::from)
                .collect();
            text.chars()
                .all(|c| c.is_ascii_graphic() || c == ' ')
                .then_some(text)
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bidi {
    Embedding { rtl: bool },
    Override,
    Isolate { rtl: bool },
}

struct Open {
    kind: Bidi,
    index: usize,
    latin_before: usize,
}

fn is_rtl_letter(c: char) -> bool {
    matches!(
        u32::from(c),
        0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFE | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF
    ) && c.is_alphabetic()
}

#[derive(Default)]
struct Levels {
    stack: Vec<Open>,
    embeddings: usize,
    isolates: usize,
    latin: usize,
}

impl Levels {
    fn open(&mut self, kind: Bidi, index: usize) {
        match kind {
            Bidi::Isolate { .. } => self.isolates += 1,
            Bidi::Embedding { .. } | Bidi::Override => self.embeddings += 1,
        }
        self.stack.push(Open {
            kind,
            index,
            latin_before: self.latin,
        });
    }

    fn pop(&mut self) -> Option<(Open, bool)> {
        let open = self.stack.pop()?;
        match open.kind {
            Bidi::Isolate { .. } => self.isolates -= 1,
            Bidi::Embedding { .. } | Bidi::Override => self.embeddings -= 1,
        }
        let latin = self.latin > open.latin_before;
        Some((open, latin))
    }
}

fn bidi(
    chars: &[(usize, char)],
    line_has_rtl: bool,
    hits: &mut Vec<Hit>,
    reordered_latin: &mut Vec<(usize, usize)>,
) {
    let controls = chars
        .iter()
        .filter(|&&(_, c)| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .count();
    if controls == 0 {
        return;
    }
    let mut levels = Levels::default();
    let mut problem: Option<(usize, &'static str, ShieldSeverity)> = None;
    let mut note = |index: usize, text: &'static str, severity: ShieldSeverity| {
        if problem
            .as_ref()
            .is_none_or(|&(_, _, known)| severity > known)
        {
            problem = Some((index, text, severity));
        }
    };
    let mut push_reordered = |open: Option<usize>, end: usize| {
        if let Some(open) = open {
            let start = end_of(chars, open);
            while reordered_latin
                .last()
                .is_some_and(|&(inner, _)| inner >= start)
            {
                reordered_latin.pop();
            }
            reordered_latin.push((start, end));
        }
    };
    for (index, &(at, c)) in chars.iter().enumerate() {
        match c {
            '\u{202A}' | '\u{202B}' | '\u{202D}' | '\u{202E}' => {
                let kind = if matches!(c, '\u{202D}' | '\u{202E}') {
                    Bidi::Override
                } else {
                    Bidi::Embedding {
                        rtl: c == '\u{202B}',
                    }
                };
                if levels.embeddings > 0 {
                    note(
                        index,
                        "nests one bidirectional embedding or override in another",
                        ShieldSeverity::Medium,
                    );
                }
                levels.open(kind, index);
            }
            '\u{2066}'..='\u{2068}' => levels.open(
                Bidi::Isolate {
                    rtl: c != '\u{2066}',
                },
                index,
            ),
            '\u{202C}' => {
                if levels
                    .stack
                    .last()
                    .is_some_and(|open| !matches!(open.kind, Bidi::Isolate { .. }))
                {
                    push_reordered(note_reordering(levels.pop(), line_has_rtl, &mut note), at);
                }
            }
            '\u{2069}' => {
                if levels.isolates > 0 {
                    while let Some((open, latin)) = levels.pop() {
                        let isolate = matches!(open.kind, Bidi::Isolate { .. });
                        push_reordered(
                            note_reordering(Some((open, latin)), line_has_rtl, &mut note),
                            at,
                        );
                        if isolate {
                            break;
                        }
                    }
                }
            }
            c if c.is_ascii_alphanumeric() || is_latin_letter(c) => levels.latin += 1,
            _ => {}
        }
    }
    if let Some(open) = levels.stack.first() {
        note(
            open.index,
            "does not close its bidirectional control on the line",
            ShieldSeverity::Medium,
        );
    }
    while let Some(closed) = levels.pop() {
        push_reordered(
            note_reordering(Some(closed), line_has_rtl, &mut note),
            end_of(chars, chars.len() - 1),
        );
    }
    if controls >= 6 && !line_has_rtl {
        note(
            0,
            "has many bidirectional controls and no right-to-left letter",
            ShieldSeverity::Medium,
        );
    }
    if let Some((index, text, severity)) = problem {
        let start = chars.get(index).map_or(0, |&(offset, _)| offset);
        let end = end_of(chars, chars.len().saturating_sub(1));
        let line: String = chars.iter().map(|&(_, c)| c).collect();
        hits.push(Hit {
            rule: BIDI,
            severity,
            start,
            end,
            snippet: line.trim_end().to_owned(),
            message: weavon_ast::join_text!(
                "The line ",
                text,
                ", so its display order differs from its byte order."
            ),
        });
    }
}

fn note_reordering(
    closed: Option<(Open, bool)>,
    line_has_rtl: bool,
    note: &mut impl FnMut(usize, &'static str, ShieldSeverity),
) -> Option<usize> {
    let (open, latin) = closed?;
    match open.kind {
        Bidi::Override if latin => note(
            open.index,
            "reverses the display order of Latin text with a bidirectional override",
            ShieldSeverity::High,
        ),
        Bidi::Embedding { rtl: true } | Bidi::Isolate { rtl: true } if latin && !line_has_rtl => {
            note(
                open.index,
                "puts Latin text in a right-to-left control on a line with no right-to-left letter",
                ShieldSeverity::Medium,
            );
        }
        _ => return None,
    }
    Some(open.index)
}
