mod format;

use std::str::Split;
use std::sync::OnceLock;

use super::intent::Kind;
use format::{PATTERN_END, STEP_END};

static RULES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shield_rules.zlib"));
static COLORS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shield_colors.zlib"));
static ENGLISH_PATTERNS: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/shield_patterns_english.zlib"));
static OTHER_PATTERNS: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/shield_patterns_other.zlib"));

fn inflate(cell: &'static OnceLock<String>, blob: &[u8]) -> &'static str {
    cell.get_or_init(|| {
        weavon_data::inflate_zlib(blob)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_default()
    })
}

fn pairs(text: &'static str) -> Vec<(&'static str, &'static str)> {
    let mut fields = text.split('\0');
    let mut pairs = Vec::new();
    while let (Some(first), Some(second)) = (fields.next(), fields.next()) {
        pairs.push((first, second));
    }
    pairs
}

pub(crate) fn rule_text(index: usize) -> (&'static str, &'static str) {
    static TEXT: OnceLock<String> = OnceLock::new();
    static TABLE: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    TABLE
        .get_or_init(|| pairs(inflate(&TEXT, RULES)))
        .get(index)
        .copied()
        .unwrap_or_default()
}

pub(crate) fn color(name: &str) -> Option<&'static str> {
    static TEXT: OnceLock<String> = OnceLock::new();
    static TABLE: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    let table = TABLE.get_or_init(|| pairs(inflate(&TEXT, COLORS)));
    let index = table.binary_search_by(|&(key, _)| key.cmp(name)).ok()?;
    table.get(index).map(|&(_, hex)| hex)
}

pub(crate) struct Pattern {
    pub(crate) order: usize,
    pub(crate) kind: Kind,
    pub(crate) gap: usize,
    steps: &'static str,
}

impl Pattern {
    pub(crate) fn steps(&self) -> impl Iterator<Item = Split<'static, char>> {
        self.steps.split(STEP_END).map(|step| step.split('\0'))
    }
}

pub(crate) fn english_patterns() -> impl Iterator<Item = Pattern> {
    static TEXT: OnceLock<String> = OnceLock::new();
    records(inflate(&TEXT, ENGLISH_PATTERNS))
}

pub(crate) fn all_patterns() -> Vec<Pattern> {
    static TEXT: OnceLock<String> = OnceLock::new();
    let mut all: Vec<Pattern> = english_patterns().collect();
    for pattern in records(inflate(&TEXT, OTHER_PATTERNS)) {
        let at = all.partition_point(|known| known.order < pattern.order);
        all.insert(at, pattern);
    }
    all
}

fn records(text: &'static str) -> impl Iterator<Item = Pattern> {
    text.split_terminator(PATTERN_END).map_while(pattern)
}

fn pattern(text: &'static str) -> Option<Pattern> {
    let (head, steps) = text.split_once(STEP_END)?;
    let mut head = head.split(' ').map(|field| field.parse::<usize>().ok());
    Some(Pattern {
        order: head.next()??,
        kind: *Kind::ALL.get(head.next()??)?,
        gap: head.next()??,
        steps,
    })
}

#[cfg(test)]
mod tests {
    use super::{ENGLISH_PATTERNS, OTHER_PATTERNS, PATTERN_END, all_patterns, english_patterns};

    fn records(blob: &[u8]) -> usize {
        let text = weavon_data::inflate_zlib(blob).unwrap_or_default();
        String::from_utf8_lossy(&text)
            .split_terminator(PATTERN_END)
            .count()
    }

    #[test]
    fn each_record_of_the_pattern_blobs_parses_in_the_order_of_the_scan() {
        let english = records(ENGLISH_PATTERNS);
        let other = records(OTHER_PATTERNS);
        assert!(english > 0 && other > 0);
        assert_eq!(english_patterns().count(), english);
        let all = all_patterns();
        assert_eq!(all.len(), english + other);
        for (order, pattern) in all.iter().enumerate() {
            assert_eq!(pattern.order, order);
        }
    }
}
