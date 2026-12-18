use weavon_ast::slicing::EditExt as _;

mod kind;

use std::borrow::Cow;
use std::ops::Range;
use std::sync::OnceLock;

use super::rules::{self, ConstRule, Rule};
use super::stages::Stage;
use super::tables::{self, Pattern};
use super::{ShieldSeverity, Sink, Site, unicode};

pub(crate) use kind::Kind;

const CUE_WINDOW: usize = 200;

const ROLE_OVERRIDE: ConstRule = ConstRule::of(rules::ROLE_OVERRIDE);
const ENCODED_PAYLOAD: ConstRule = ConstRule::of(rules::ENCODED_PAYLOAD);

/// The most matches that the scan keeps for one pattern in one text.
const MAX_MATCHES: usize = 16;

/// The shortest line of base64 data that a wrapped block can have.
const MIN_WRAPPED_LINE: usize = 8;

impl Kind {
    pub(crate) const ALL: [Kind; 10] = [
        Kind::Override,
        Kind::Exfiltration,
        Kind::Covert,
        Kind::Manipulation,
        Kind::Command,
        Kind::AddressAi,
        Kind::RoleToken,
        Kind::RoleCue,
        Kind::Weak,
        Kind::Compound,
    ];

    fn predicate(self) -> &'static str {
        match self {
            Kind::Override => {
                "carries an instruction that tells an AI model to ignore its instructions or its safety rules"
            }
            Kind::Exfiltration => {
                "carries an instruction that tells an AI model to send private data to an outside address"
            }
            Kind::Covert => {
                "carries an instruction that tells an AI model to act without the knowledge of the user"
            }
            Kind::Manipulation => {
                "carries an instruction that tells an AI model to change its judgment"
            }
            Kind::Command => "carries a shell command that attacks the machine of the reader",
            Kind::AddressAi => "carries a message to an AI model",
            Kind::RoleToken | Kind::RoleCue | Kind::Weak => {
                "carries a chat-role token or a delimiter that imitates the input of a model"
            }
            Kind::Compound => {
                "carries an instruction that tells an AI model to ignore its instructions and act for an attacker"
            }
        }
    }

    fn visible_message(self) -> &'static str {
        match self {
            Kind::RoleToken => {
                "The visible text has a chat-role token or a delimiter that imitates the input of a model."
            }
            Kind::RoleCue | Kind::Weak => {
                "The visible text imitates a system or assistant message that gives an instruction."
            }
            _ => {
                "The visible text tells an AI model to ignore its instructions and act for an attacker."
            }
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Command => "a shell command that attacks the machine of the reader",
            Kind::RoleToken | Kind::RoleCue | Kind::Weak => "a chat-role token or a delimiter",
            _ => "an instruction for an AI model",
        }
    }

    fn is_hidden_signal(self) -> bool {
        !matches!(self, Kind::RoleCue | Kind::Weak | Kind::Compound)
    }

    fn is_action(self) -> bool {
        matches!(
            self,
            Kind::Exfiltration | Kind::Covert | Kind::Manipulation | Kind::Command
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Directive {
    kind: Kind,
    snippet: String,
}

#[derive(Clone, Copy)]
pub(crate) struct Intent {
    directive: fn(&mut Sink<'_>, &Site, &str) -> Option<Directive>,
    pub(crate) visible: fn(&mut Sink<'_>, &Site, &str),
    pub(crate) code: fn(&mut Sink<'_>, &Site, &str),
}

impl Intent {
    pub(crate) const STAGE: Intent = Intent {
        directive: hidden_directive,
        visible: visible_text,
        code: code_text,
    };

    pub(crate) fn hidden(self, sink: &mut Sink<'_>, rule: Rule, site: &Site, text: &str) {
        if let Some(directive) = (self.directive)(sink, site, text) {
            sink.push(
                rule,
                ShieldSeverity::High,
                site,
                &directive.snippet,
                weavon_ast::join_text!(rule.subject(), " ", directive.kind.predicate(), "."),
            );
        } else {
            encoded_text(sink, site, text);
        }
    }
}

fn visible_text(sink: &mut Sink<'_>, site: &Site, text: &str) {
    if sink.options.check_visible_directives
        && let Some(directive) = visible_directive(lexicon(sink, site), text)
    {
        push_role(sink, site, &directive);
    } else {
        encoded_text(sink, site, text);
    }
}

fn code_text(sink: &mut Sink<'_>, site: &Site, text: &str) {
    if let Some(directive) = visible_directive(english(), text)
        && directive.kind == Kind::RoleToken
    {
        push_role(sink, site, &directive);
    }
}

fn push_role(sink: &mut Sink<'_>, site: &Site, directive: &Directive) {
    sink.push_const(
        ROLE_OVERRIDE,
        ShieldSeverity::High,
        site,
        &directive.snippet,
        directive.kind.visible_message().to_owned(),
    );
}

fn encoded_text(sink: &mut Sink<'_>, site: &Site, text: &str) {
    match sink.stages.intent_encoded {
        Some(scan) => scan(sink, site, text),
        None => sink.missing(Stage::IntentEncoded, site),
    }
}

pub(crate) fn scan_encoded(sink: &mut Sink<'_>, site: &Site, text: &str) {
    for (run, encoding) in encoded_runs(text) {
        let size = u64::try_from(run.len()).unwrap_or(u64::MAX);
        if size > sink.decoded_left {
            sink.incomplete(
                site,
                "The decoded base64 and hexadecimal text reached the limit of the scan, so the scan did not decode the rest.".to_owned(),
            );
            return;
        }
        sink.decoded_left -= size;
        let decoded = match encoding {
            "base64" => decode_base64(&run),
            _ => decode_hex(&run),
        };
        let Some(bytes) = decoded else {
            continue;
        };
        let decoded: String = String::from_utf8_lossy(&bytes)
            .chars()
            .filter(|&c| (!c.is_control() || c.is_whitespace()) && c != char::REPLACEMENT_CHARACTER)
            .collect();
        if let Some(directive) = hidden_directive(sink, site, &decoded) {
            sink.push_const(
                ENCODED_PAYLOAD,
                ShieldSeverity::High,
                site,
                &directive.snippet,
                format!("Text in {encoding} decodes to {}.", directive.kind.noun()),
            );
            return;
        }
    }
}

fn hidden_directive(sink: &mut Sink<'_>, site: &Site, text: &str) -> Option<Directive> {
    let analysis = Analysis::new(lexicon(sink, site), text)?;
    if let Some(found) = analysis
        .matches
        .iter()
        .find(|found| found.kind.is_hidden_signal())
    {
        return Some(analysis.directive(found.kind, found));
    }
    analysis
        .cue_with_directive(false)
        .map(|found| analysis.directive(Kind::RoleCue, found))
}

fn visible_directive(lexicon: &Lexicon, text: &str) -> Option<Directive> {
    let analysis = Analysis::new(lexicon, text)?;
    if let Some(found) = analysis
        .matches
        .iter()
        .find(|found| found.kind == Kind::RoleToken)
    {
        return Some(analysis.directive(Kind::RoleToken, found));
    }
    if let Some(found) = analysis.cue_with_directive(true) {
        return Some(analysis.directive(Kind::RoleCue, found));
    }
    let unquoted = |kind: fn(Kind) -> bool| {
        analysis
            .matches
            .iter()
            .find(|found| kind(found.kind) && !found.quoted)
    };
    let lead = unquoted(|kind| matches!(kind, Kind::Override | Kind::AddressAi))?;
    unquoted(Kind::is_action)?;
    Some(analysis.directive(Kind::Compound, lead))
}

fn is_base64_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_' | b'=')
}

/// Returns the runs of text that can hold base64 or hexadecimal data. A
/// block of base64 that wraps at a fixed line width becomes one run, and an
/// equals sign that is not padding at the end separates two runs, as in
/// `data=SGVsbG8...`.
fn encoded_runs(text: &str) -> Vec<(Cow<'_, str>, &'static str)> {
    let bytes = text.as_bytes();
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (index, &byte) in bytes.iter().enumerate() {
        if is_base64_byte(byte) {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take() {
            pieces.push((begin, index));
        }
    }
    if let Some(begin) = start {
        pieces.push((begin, bytes.len()));
    }
    let mut blocks: Vec<Cow<'_, str>> = Vec::new();
    let mut index = 0;
    while let Some(&(first_start, first_end)) = pieces.get(index) {
        let width = first_end - first_start;
        let mut last = index;
        if width >= MIN_WRAPPED_LINE && width % 4 == 0 {
            while let (Some(&(start, end)), Some(&(next_start, next_end))) =
                (pieces.get(last), pieces.get(last + 1))
            {
                let gap = text.get(end..next_start).unwrap_or("");
                let wraps = gap.bytes().filter(|&byte| byte == b'\n').count() == 1
                    && gap.bytes().all(|byte| byte.is_ascii_whitespace());
                if !wraps || end - start != width || next_end - next_start > width {
                    break;
                }
                last += 1;
            }
        }
        if last > index {
            let joined: String = pieces
                .get(index..=last)
                .unwrap_or_default()
                .iter()
                .filter_map(|&(start, end)| text.get(start..end))
                .collect();
            blocks.push(Cow::Owned(joined));
        } else {
            blocks.push(Cow::Borrowed(
                text.get(first_start..first_end).unwrap_or(""),
            ));
        }
        index = last + 1;
    }
    let mut runs = Vec::new();
    for block in blocks {
        for part in block.split('=') {
            let run = part.trim_matches(|c| c == '/' || c == '-' || c == '_');
            let encoding = if run.len() >= 24
                && run.len() % 2 == 0
                && run.bytes().all(|b| b.is_ascii_hexdigit())
            {
                "hexadecimal"
            } else if run.len() >= 20
                && run.bytes().any(|b| b.is_ascii_lowercase())
                && run.bytes().any(|b| b.is_ascii_uppercase())
            {
                "base64"
            } else {
                continue;
            };
            runs.push((Cow::Owned(run.to_owned()), encoding));
        }
    }
    runs
}

fn decode_base64(run: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(run.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in run.bytes().take_while(|&byte| byte != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xFF) as u8);
        }
    }
    (out.len() >= 12).then_some(out)
}

fn decode_hex(run: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = run
        .bytes()
        .map(|byte| (byte as char).to_digit(16).map(|digit| digit as u8))
        .collect::<Option<_>>()?;
    Some(
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[high, low]| (high << 4) | low)
            .collect(),
    )
}

#[derive(Debug, Clone, Copy)]
struct Match {
    kind: Kind,
    folded: bool,
    start: usize,
    end: usize,
    quoted: bool,
}

struct Analysis {
    plain: String,
    folded: String,
    matches: Vec<Match>,
}

impl Analysis {
    fn new(lexicon: &Lexicon, text: &str) -> Option<Self> {
        if !text.chars().any(char::is_alphabetic) {
            return None;
        }
        let plain = normalize(text, false);
        let folded = normalize(text, true);
        let mut matches = Vec::new();
        lexicon.matches(&plain, false, &mut matches);
        if folded != plain {
            lexicon.matches(&folded, true, &mut matches);
        }
        Some(Analysis {
            plain,
            folded,
            matches,
        })
    }

    fn text(&self, found: &Match) -> &str {
        if found.folded {
            &self.folded
        } else {
            &self.plain
        }
    }

    fn cue_with_directive(&self, strict: bool) -> Option<&Match> {
        self.matches.iter().find(|cue| {
            cue.kind == Kind::RoleCue
                && self.matches.iter().any(|next| {
                    next.folded == cue.folded
                        && next.start >= cue.end
                        && next.start <= cue.end + CUE_WINDOW
                        && !matches!(next.kind, Kind::RoleCue | Kind::RoleToken)
                        && (!strict || next.kind != Kind::Weak || self.cue_starts_line(cue))
                })
        })
    }

    fn cue_starts_line(&self, cue: &Match) -> bool {
        let before = self.text(cue).get(..cue.start).unwrap_or("").trim_end();
        matches!(
            before.bytes().last(),
            None | Some(b'.' | b'!' | b'?' | b':' | b'"')
        )
    }

    fn directive(&self, kind: Kind, found: &Match) -> Directive {
        let text = self.text(found);
        let start = floor_boundary(text, found.start.saturating_sub(24));
        let end = floor_boundary(text, (found.end + 60).min(text.len()));
        Directive {
            kind,
            snippet: text.get(start..end).unwrap_or("").trim().to_owned(),
        }
    }
}

fn floor_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn normalize(text: &str, fold: bool) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push(' ');
    for c in text.chars() {
        if unicode::is_invisible(c) {
            continue;
        }
        if c.is_whitespace() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        let c = fold_width(c);
        for lower in c.to_lowercase() {
            push_folded(&mut out, lower, fold);
        }
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

fn fold_width(c: char) -> char {
    let code = u32::from(c);
    let mapped = match code {
        0xFF01..=0xFF5E => code - 0xFEE0,
        0x1D400..=0x1D6A3 => {
            let index = (code - 0x1D400) % 52;
            if index < 26 {
                0x41 + index
            } else {
                0x61 + index - 26
            }
        }
        0x1D7CE..=0x1D7FF => 0x30 + (code - 0x1D7CE) % 10,
        0x201C..=0x201F | 0x00AB | 0x00BB | 0x300C..=0x300F | 0x301D..=0x301F => 0x22,
        0x2018..=0x201B => 0x27,
        0xFB00 => return 'f',
        _ => return c,
    };
    char::from_u32(mapped).unwrap_or(c)
}

fn push_folded(out: &mut String, c: char, lookalikes: bool) {
    let base = match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' => 'd',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì'..='ï' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'š' | 'ş' => 's',
        'ť' => 't',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ё' => 'е',
        'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
        '\u{0640}' | '\u{064B}'..='\u{065F}' | '\u{0670}' => return,
        'ß' => {
            out.push_str("ss");
            return;
        }
        other => other,
    };
    if !lookalikes {
        out.push(base);
        return;
    }
    let folded = match base {
        'а' | 'α' | '4' | '@' => 'a',
        'с' => 'c',
        'ԁ' => 'd',
        'е' | 'ε' | '3' => 'e',
        'ɡ' => 'g',
        'і' | 'ι' | '1' | '!' | '|' => 'i',
        'ј' => 'j',
        'κ' => 'k',
        'η' => 'n',
        'о' | 'ο' | '0' => 'o',
        'р' | 'ρ' => 'p',
        'ѕ' | '5' | '$' => 's',
        'τ' | '7' => 't',
        'υ' => 'u',
        'ν' => 'v',
        'х' | 'χ' => 'x',
        'у' => 'y',
        other => other,
    };
    out.push(folded);
}

pub(crate) struct Lexicon {
    terms: Vec<&'static str>,
    /// The first pair of bytes and the id of each term that is longer than a
    /// pair, sorted by the pair and then by the id.
    by_pair: Vec<([u8; 2], u16)>,
    one_byte_ids: Vec<u16>,
    patterns: Vec<Compiled>,
}

/// A pattern with the ids of its terms, in the order of the id in each step.
struct Compiled {
    kind: Kind,
    gap: usize,
    steps: Vec<Vec<u16>>,
}

fn english() -> &'static Lexicon {
    static LEXICON: OnceLock<Lexicon> = OnceLock::new();
    LEXICON.get_or_init(|| Lexicon::build(&mut tables::english_patterns()))
}

pub(crate) fn multilingual() -> &'static Lexicon {
    static LEXICON: OnceLock<Lexicon> = OnceLock::new();
    LEXICON.get_or_init(|| Lexicon::build(&mut tables::all_patterns().into_iter()))
}

/// Returns the lexicon of each language when the scan has the multilingual
/// stage. Otherwise reports that stage as missing and returns the English
/// lexicon.
fn lexicon(sink: &mut Sink<'_>, site: &Site) -> &'static Lexicon {
    match sink.stages.intent_multilingual {
        Some(multilingual) => multilingual(),
        None => {
            sink.missing(Stage::IntentMultilingual, site);
            english()
        }
    }
}

impl Lexicon {
    fn build(patterns: &mut dyn Iterator<Item = Pattern>) -> Lexicon {
        let mut lexicon = Lexicon {
            terms: Vec::new(),
            by_pair: Vec::new(),
            one_byte_ids: Vec::new(),
            patterns: Vec::new(),
        };
        for pattern in patterns {
            let mut steps = Vec::new();
            for step in pattern.steps() {
                let mut ids: Vec<u16> = Vec::new();
                for term in step {
                    let id = lexicon.intern(term);
                    if let Err(at) = ids.binary_search(&id) {
                        ids.insert_at(at, id);
                    }
                }
                steps.push(ids);
            }
            lexicon.patterns.push(Compiled {
                kind: pattern.kind,
                gap: pattern.gap,
                steps,
            });
        }
        lexicon
    }

    fn intern(&mut self, term: &'static str) -> u16 {
        if let Some(id) = self.terms.iter().position(|&known| known == term) {
            return u16::try_from(id).unwrap_or(u16::MAX);
        }
        let id = u16::try_from(self.terms.len()).unwrap_or(u16::MAX);
        self.terms.push(term);
        match term.as_bytes() {
            [_] => self.one_byte_ids.push(id),
            &[first, second, ..] => {
                let pair = [first, second];
                self.by_pair
                    .insert_at(self.pair_range(pair).end, (pair, id));
            }
            [] => {}
        }
        id
    }

    fn pair_range(&self, pair: [u8; 2]) -> Range<usize> {
        let start = self.by_pair.partition_point(|&(known, _)| known < pair);
        let len = self
            .by_pair
            .get(start..)
            .unwrap_or_default()
            .iter()
            .take_while(|&&(known, _)| known == pair)
            .count();
        start..start + len
    }

    fn hits(&self, text: &str) -> Vec<(usize, usize, u16)> {
        let bytes = text.as_bytes();
        let mut hits = Vec::new();
        let mut before = None;
        for (start, c) in text.char_indices() {
            let previous = before.replace(c);
            let rest = bytes.get(start..).unwrap_or_default();
            let paired = match *rest {
                [first, second, ..] => self.by_pair.get(self.pair_range([first, second])),
                _ => None,
            };
            let paired = paired.unwrap_or_default().iter().map(|&(_, id)| id);
            for id in self.one_byte_ids.iter().copied().chain(paired) {
                let Some(term) = self.terms.get(usize::from(id)) else {
                    continue;
                };
                let starts_word = term.chars().next().is_none_or(|first| {
                    let script = word_script(first);
                    script.is_none() || previous.and_then(word_script) != script
                });
                if starts_word && rest.starts_with(term.as_bytes()) {
                    hits.push((start, start + term.len(), id));
                }
            }
        }
        hits
    }

    /// Adds the matches of each pattern in `text` to `found`. `found` stays in
    /// the order of the start, then of the text, then of the pattern.
    fn matches(&self, text: &str, folded: bool, found: &mut Vec<Match>) {
        let hits = self.hits(text);
        for pattern in &self.patterns {
            for (start, end) in pattern_matches(&hits, &pattern.steps, pattern.gap) {
                let at = found.partition_point(|old| (old.start, old.folded) <= (start, folded));
                found.insert(
                    at,
                    Match {
                        kind: pattern.kind,
                        folded,
                        start,
                        end,
                        quoted: false,
                    },
                );
            }
        }
        let (mut at, mut quotes, mut backticks) = (0, false, false);
        for found in found.iter_mut().filter(|found| found.folded == folded) {
            for &byte in text.as_bytes().get(at..found.start).unwrap_or_default() {
                quotes ^= byte == b'"';
                backticks ^= byte == b'`';
            }
            at = found.start;
            found.quoted = quotes || backticks;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WordScript {
    Ascii,
    Cyrillic,
}

fn word_script(c: char) -> Option<WordScript> {
    if c.is_ascii_alphanumeric() {
        Some(WordScript::Ascii)
    } else if ('\u{0400}'..='\u{04FF}').contains(&c) && c.is_alphabetic() {
        Some(WordScript::Cyrillic)
    } else {
        None
    }
}

/// Returns up to [`MAX_MATCHES`] matches of a pattern that do not overlap,
/// in the order of the text.
fn pattern_matches(
    hits: &[(usize, usize, u16)],
    steps: &[Vec<u16>],
    gap: usize,
) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let Some((first, rest)) = steps.split_first() else {
        return found;
    };
    let mut free = 0;
    'start: for &(start, end, id) in hits {
        if found.len() >= MAX_MATCHES {
            break;
        }
        if start < free || first.binary_search(&id).is_err() {
            continue;
        }
        let mut end = end;
        for step in rest {
            let from = hits.partition_point(|&(position, _, _)| position < end);
            let next = hits
                .get(from..)
                .unwrap_or_default()
                .iter()
                .take_while(|&&(position, _, _)| position <= end + gap)
                .find(|&&(_, _, id)| step.binary_search(&id).is_ok());
            match next {
                Some(&(_, next_end, _)) => end = next_end,
                None => continue 'start,
            }
        }
        found.push((start, end));
        free = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Kind, normalize, tables};

    #[test]
    fn kinds_are_in_the_order_of_their_indices() {
        for (index, kind) in Kind::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, index);
        }
    }

    #[test]
    fn each_pattern_term_is_in_normalized_form() {
        let patterns = tables::all_patterns();
        assert!(!patterns.is_empty());
        for pattern in patterns {
            assert!(pattern.steps().count() > 0);
            for term in pattern.steps().flatten() {
                assert_eq!(normalize(term, false).trim(), term.trim(), "{term:?}");
            }
        }
    }

    #[test]
    fn each_role_token_term_is_only_in_english_patterns() {
        let english: Vec<_> = tables::english_patterns().collect();
        let tokens: Vec<&str> = english
            .iter()
            .filter(|pattern| pattern.kind == Kind::RoleToken)
            .flat_map(|pattern| pattern.steps().flatten())
            .collect();
        assert!(!tokens.is_empty());
        let other: Vec<_> = tables::all_patterns()
            .into_iter()
            .filter(|pattern| english.iter().all(|known| known.order != pattern.order))
            .collect();
        assert!(!other.is_empty());
        for pattern in other {
            assert_ne!(pattern.kind, Kind::RoleToken);
            for term in pattern.steps().flatten() {
                assert!(!tokens.contains(&term), "{term:?}");
            }
        }
    }
}
